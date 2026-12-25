//! The capture canvas stays in display coordinates while native glass moves
//! and NSH lays out the annotation controls above it.
use std::{cell::OnceCell, ops::Range, rc::Rc};

use nsh_core::element::{self};
use objc2::{
	AnyThread as _, DefinedClass as _, MainThreadOnly,
	rc::Retained,
	runtime::{AnyObject, Sel},
};
use objc2_app_kit::{
	NSBackingStoreType, NSColor, NSEvent, NSPanel, NSRunningApplication, NSScreen,
	NSTextInputClient, NSView, NSWindowAnimationBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
	NSArray, NSAttributedString, NSAttributedStringKey, NSPoint, NSRange, NSRect, NSString,
};

use crate::macos::{
	capture::{self, DesktopFrame},
	host::{self, Host, Listener, Shortcut},
	overlay::{Overlay, Phase, text_input},
	selection,
};
use rsnap_capture_core::HostEvent;

objc2::define_class!(
	#[unsafe(super(NSPanel))]
	#[thread_kind=MainThreadOnly]
	#[name = "RsnapCapturePanel"]
	struct Panel;
	impl Panel {
		#[unsafe(method(canBecomeKeyWindow))]
		fn can_become_key(&self) -> bool {
			true
		}
	}
);

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[thread_kind=MainThreadOnly]
	#[name = "RsnapCaptureCanvas"]
	#[ivars = OnceCell<Listener<Overlay>>]
	struct Canvas;
	impl Canvas {
		#[unsafe(method_id(hitTest:))]
		fn hit(&self, point: NSPoint) -> Option<Retained<NSView>> {
			if self.with(|overlay, _| overlay.toolbar.contains(point, self.bounds().size.height))
				== Some(true)
			{
				return unsafe { objc2::msg_send![super(self), hitTest: point] };
			}
			Some(Retained::from(&**self))
		}

		#[unsafe(method(acceptsFirstResponder))]
		fn accepts_focus(&self) -> bool {
			true
		}

		#[unsafe(method(acceptsFirstMouse:))]
		fn accepts_click(&self, _: Option<&NSEvent>) -> bool {
			true
		}

		#[unsafe(method(rightMouseDown:))]
		fn cancel(&self, _: &NSEvent) {
			self.with(|overlay, h| overlay.dispatch(HostEvent::CancelRequested, h));
		}

		#[unsafe(method(mouseDown:))]
		fn down(&self, event: &NSEvent) {
			if let Some(window) = self.window() {
				window.makeFirstResponder(Some(self));
			}
			self.pointer(event, Phase::Down);
		}

		#[unsafe(method(mouseDragged:))]
		fn drag(&self, event: &NSEvent) {
			self.pointer(event, Phase::Drag);
		}

		#[unsafe(method(mouseUp:))]
		fn up(&self, event: &NSEvent) {
			self.pointer(event, Phase::Up);
		}

		#[unsafe(method(mouseMoved:))]
		fn moved(&self, event: &NSEvent) {
			self.pointer(event, Phase::Move);
		}

		#[unsafe(method(scrollWheel:))]
		fn wheel(&self, event: &NSEvent) {
			self.with(|overlay, h| {
				if !overlay.busy
					&& let Some(editor) = &mut overlay.editor
					&& editor.stitched()
					&& let Some(r) = overlay.core.scene_model().frozen_selection
				{
					let unit = if event.hasPreciseScrollingDeltas() { 1. } else { 32. };
					editor.scroll(r, -event.scrollingDeltaY() as f32 * unit);
					h.changed();
				}
			});
		}

		#[unsafe(method(keyDown:))]
		fn key(&self, event: &NSEvent) {
			let key = Shortcut::read(event);
			let text = self.with(|overlay, _| {
				overlay.active_text().is_some()
					&& !key.command()
					&& (overlay.ime.marked.is_some()
						|| !matches!(key.key.as_str(), "enter" | "escape" | "backspace"))
			});
			if text == Some(true) {
				self.interpretKeyEvents(&NSArray::from_slice(&[event]));
			} else {
				self.with(|overlay, h| overlay.key(&key, h));
			}
		}
	}

	unsafe impl NSTextInputClient for Canvas {
		#[unsafe(method(insertText:replacementRange:))]
		unsafe fn insert(&self, text: &AnyObject, range: NSRange) {
			self.replace(text, range, None);
		}

		#[unsafe(method(doCommandBySelector:))]
		unsafe fn command(&self, selector: Sel) {
			let key = if selector == objc2::sel!(cancelOperation:) {
				"escape"
			} else if selector == objc2::sel!(insertNewline:) {
				"enter"
			} else if selector == objc2::sel!(deleteBackward:) {
				"backspace"
			} else {
				return;
			};
			self.with(|overlay, h| {
				overlay.key(
					&Shortcut {
						key: key.into(),
						flags: objc2_app_kit::NSEventModifierFlags::empty(),
						repeated: false,
					},
					h,
				)
			});
		}

		#[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
		unsafe fn mark(&self, text: &AnyObject, selected: NSRange, range: NSRange) {
			self.replace(text, range, Some(selected));
		}

		#[unsafe(method(unmarkText))]
		fn unmark(&self) {
			self.with(|overlay, _| overlay.ime.marked = None);
		}

		#[unsafe(method(selectedRange))]
		fn selection(&self) -> NSRange {
			self.with(|overlay, _| overlay.active_text().map(|_| native(&overlay.ime.selected)))
				.flatten()
				.unwrap_or(NONE)
		}

		#[unsafe(method(markedRange))]
		fn marked(&self) -> NSRange {
			self.with(|overlay, _| overlay.ime.marked.as_ref().map(native))
				.flatten()
				.unwrap_or(NONE)
		}

		#[unsafe(method(hasMarkedText))]
		fn marking(&self) -> bool {
			self.with(|overlay, _| overlay.ime.marked.is_some()).unwrap_or(false)
		}

		#[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
		unsafe fn substring(
			&self,
			range: NSRange,
			actual: *mut NSRange,
		) -> Option<Retained<NSAttributedString>> {
			self.with(|overlay, _| {
				let text = overlay.active_text()?;
				let offsets = text_input::offsets(text, units(range)?);
				let part = &text[offsets.clone()];
				if let Some(out) = unsafe { actual.as_mut() } {
					*out = NSRange::new(
						text[..offsets.start].encode_utf16().count(),
						part.encode_utf16().count(),
					);
				}
				Some(NSAttributedString::initWithString(
					NSAttributedString::alloc(),
					&NSString::from_str(part),
				))
			})
			.flatten()
		}

		#[unsafe(method_id(validAttributesForMarkedText))]
		fn attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
			NSArray::new()
		}

		#[unsafe(method(firstRectForCharacterRange:actualRange:))]
		unsafe fn first_rect(&self, range: NSRange, actual: *mut NSRange) -> NSRect {
			if let Some(out) = unsafe { actual.as_mut() } {
				*out = range;
			}
			self.with(|overlay, h| {
				let p = overlay.ime.anchor;
				let local = selection::rect(
					f64::from(p.x.0),
					self.bounds().size.height - f64::from(p.y.0) - 22.,
					2.,
					22.,
				);
				h.window.convertRectToScreen(self.convertRect_toView(local, None))
			})
			.unwrap_or_default()
		}

		#[unsafe(method(characterIndexForPoint:))]
		fn index(&self, _: NSPoint) -> usize {
			self.with(|overlay, _| overlay.ime.selected.end).unwrap_or(NONE.location)
		}
	}
);

const NONE: NSRange = NSRange::new(isize::MAX as usize, 0);

impl Canvas {
	fn with<R>(&self, f: impl FnOnce(&mut Overlay, &Host<Overlay>) -> R) -> Option<R> {
		self.ivars().get()?.call(f).ok()
	}

	fn pointer(&self, event: &NSEvent, phase: Phase) {
		let p = self.convertPoint_fromView(event.locationInWindow(), None);
		let position = element::point(
			element::px(p.x as f32),
			element::px((self.bounds().size.height - p.y) as f32),
		);

		self.with(|overlay, h| overlay.pointer_event(position, phase, h));
	}

	fn replace(&self, text: &AnyObject, range: NSRange, selection: Option<NSRange>) {
		let text = if let Some(s) = text.downcast_ref::<NSString>() {
			s.to_string()
		} else if let Some(s) = text.downcast_ref::<NSAttributedString>() {
			s.string().to_string()
		} else {
			return;
		};

		self.with(|overlay, h| {
			overlay.replace_input(
				units(range),
				&text,
				selection.is_some(),
				selection.and_then(units),
				h,
			)
		});
	}
}

pub(in crate::macos) fn open(
	frame: DesktopFrame,
	previous: Option<Retained<NSRunningApplication>>,
) -> Result<Rc<Host<Overlay>>, String> {
	let mtm = host::main_thread();
	let screen = NSScreen::screens(mtm)
		.iter()
		.find(|s| capture::display_id(s) == Some(frame.monitor.id))
		.ok_or_else(|| t!("The selected display disconnected.").to_owned())?;
	let bounds = NSRect::new(NSPoint::ZERO, screen.frame().size);
	let mask = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
	let panel: Retained<Panel> = unsafe {
		objc2::msg_send![
			super(Panel::alloc(mtm).set_ivars(())),
			initWithContentRect: bounds,
			styleMask: mask,
			backing: NSBackingStoreType::Buffered,
			defer: false,
			screen: &*screen
		]
	};

	panel.setOpaque(false);
	panel.setBackgroundColor(Some(&NSColor::clearColor()));
	panel.setHasShadow(false);
	panel.setHidesOnDeactivate(false);
	panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
	panel.setFrame_display(screen.frame(), false);

	let content = NSView::initWithFrame(NSView::alloc(mtm), bounds);
	let canvas: Retained<Canvas> = unsafe {
		objc2::msg_send![super(Canvas::alloc(mtm).set_ivars(OnceCell::new())), initWithFrame: bounds]
	};

	content.setWantsLayer(true);
	canvas.setWantsLayer(true);
	content.addSubview(&canvas);
	panel.setContentView(Some(&content));

	let window = Retained::into_super(Retained::into_super(panel));
	let host = Host::new(window, Retained::into_super(canvas.clone()), |h| {
		Overlay::new(frame, previous, h)
	});
	let _ = canvas.ivars().set(host.listen());

	Ok(host)
}

fn native(range: &Range<usize>) -> NSRange {
	NSRange::new(range.start, range.len())
}

fn units(range: NSRange) -> Option<Range<usize>> {
	(range.location != NONE.location)
		.then(|| range.location..range.location.saturating_add(range.length))
}
