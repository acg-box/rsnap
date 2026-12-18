use std::{
	collections::HashSet,
	sync::{Arc, OnceLock},
};

use fontdb::{Database, FaceInfo, Family, ID, Query, Stretch, Style, Weight};
use fontdue::{Font, FontSettings};
use read_fonts::{
	FontRef, TableProvider,
	tables::cmap::{CmapIterLimits, CmapSubtable, PlatformId},
};

type UnicodeCoverage = Vec<UnicodeCoverageRange>;

const NORMAL_WEIGHT_MIN: u16 = 300;
const NORMAL_WEIGHT_MAX: u16 = 700;
const MAX_SYSTEM_TEXT_FALLBACKS: usize = 16;
const MAX_SYSTEM_TEXT_COVERAGE_PROBES: usize = 64;

#[derive(Debug)]
pub(crate) struct SystemTextFontData {
	pub(crate) bytes: Arc<Vec<u8>>,
	pub(crate) index: u32,
}
impl SystemTextFontData {
	#[cfg(test)]
	pub(crate) fn from_static(bytes: &'static [u8]) -> Self {
		Self { bytes: Arc::new(bytes.to_vec()), index: 0 }
	}
}

#[derive(Debug)]
pub(crate) struct SystemTextFont {
	font_data: Arc<SystemTextFontData>,
}
impl SystemTextFont {
	pub(crate) fn font_data(&self) -> Arc<SystemTextFontData> {
		Arc::clone(&self.font_data)
	}
}

#[derive(Clone, Debug)]
struct CandidateSystemTextFont {
	face_id: ID,
	family_name: String,
	order: usize,
	weight_delta: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct UnicodeCoverageRange {
	start: u32,
	end: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SystemTextFontProbeResult {
	Selected,
	SkippedNoCoverage,
	SkippedAfterProbe,
	SkippedUnprobed,
}

pub(crate) fn system_text_fonts() -> &'static [SystemTextFont] {
	static FONTS: OnceLock<Vec<SystemTextFont>> = OnceLock::new();

	FONTS.get_or_init(load_system_text_fonts).as_slice()
}

pub(crate) fn parse_text_font(bytes: &[u8], index: u32) -> Option<Font> {
	Font::from_bytes(bytes, FontSettings { collection_index: index, ..FontSettings::default() })
		.ok()
}

fn load_system_text_fonts() -> Vec<SystemTextFont> {
	let mut database = Database::new();

	database.load_system_fonts();

	let generic_sans_face_id = database.query(&Query {
		families: &[Family::SansSerif],
		weight: Weight::NORMAL,
		stretch: Stretch::Normal,
		style: Style::Normal,
	});
	let mut candidates = database
		.faces()
		.enumerate()
		.filter_map(|(order, face)| build_candidate_system_text_font(&database, face.id, order))
		.collect::<Vec<_>>();

	if let Some(face_id) = generic_sans_face_id
		&& !candidates.iter().any(|candidate| candidate.face_id == face_id)
		&& let Some(candidate) =
			build_candidate_system_text_font(&database, face_id, candidates.len())
	{
		candidates.push(candidate);
	}

	candidates.sort_by(|left, right| {
		left.weight_delta.cmp(&right.weight_delta).then_with(|| left.order.cmp(&right.order))
	});

	select_system_text_fonts(&database, &candidates, generic_sans_face_id)
}

fn build_candidate_system_text_font(
	database: &Database,
	face_id: ID,
	order: usize,
) -> Option<CandidateSystemTextFont> {
	let face = database.face(face_id)?;

	if !is_system_text_candidate_face(face) {
		return None;
	}

	Some(CandidateSystemTextFont {
		face_id,
		family_name: primary_family_name(face)?,
		order,
		weight_delta: face.weight.0.abs_diff(Weight::NORMAL.0),
	})
}

fn is_system_text_candidate_face(face: &FaceInfo) -> bool {
	!face.monospaced
		&& face.style == Style::Normal
		&& face.stretch == Stretch::Normal
		&& (NORMAL_WEIGHT_MIN..=NORMAL_WEIGHT_MAX).contains(&face.weight.0)
}

fn select_system_text_fonts(
	database: &Database,
	candidates: &[CandidateSystemTextFont],
	generic_sans_face_id: Option<ID>,
) -> Vec<SystemTextFont> {
	let mut selected = Vec::new();
	let mut selected_face_ids = HashSet::new();
	let mut selected_families = HashSet::new();
	let mut covered_codepoints = UnicodeCoverage::new();
	let mut coverage_probes = 0_usize;

	if let Some(face_id) = generic_sans_face_id
		&& let Some(candidate) = candidates.iter().find(|candidate| candidate.face_id == face_id)
	{
		let probe_result = try_select_system_text_font(
			database,
			candidate,
			&mut selected,
			&mut selected_face_ids,
			&mut selected_families,
			&mut covered_codepoints,
		);

		coverage_probes = next_system_text_probe_count(coverage_probes, probe_result);
	}

	for candidate in candidates {
		if selected.len() >= MAX_SYSTEM_TEXT_FALLBACKS
			|| system_text_probe_budget_exhausted(coverage_probes)
		{
			break;
		}

		let probe_result = try_select_system_text_font(
			database,
			candidate,
			&mut selected,
			&mut selected_face_ids,
			&mut selected_families,
			&mut covered_codepoints,
		);

		coverage_probes = next_system_text_probe_count(coverage_probes, probe_result);
	}

	selected
}

fn next_system_text_probe_count(
	coverage_probes: usize,
	probe_result: SystemTextFontProbeResult,
) -> usize {
	match probe_result {
		SystemTextFontProbeResult::Selected
		| SystemTextFontProbeResult::SkippedNoCoverage
		| SystemTextFontProbeResult::SkippedAfterProbe => coverage_probes.saturating_add(1),
		SystemTextFontProbeResult::SkippedUnprobed => coverage_probes,
	}
}

fn system_text_probe_budget_exhausted(coverage_probes: usize) -> bool {
	coverage_probes >= MAX_SYSTEM_TEXT_COVERAGE_PROBES
}

fn try_select_system_text_font(
	database: &Database,
	candidate: &CandidateSystemTextFont,
	selected: &mut Vec<SystemTextFont>,
	selected_face_ids: &mut HashSet<ID>,
	selected_families: &mut HashSet<String>,
	covered_codepoints: &mut UnicodeCoverage,
) -> SystemTextFontProbeResult {
	if selected_face_ids.contains(&candidate.face_id)
		|| selected_families.contains(candidate.family_name.as_str())
		|| selected.len() >= MAX_SYSTEM_TEXT_FALLBACKS
	{
		return SystemTextFontProbeResult::SkippedUnprobed;
	}

	let Some(coverage_codepoints) = load_system_text_coverage(database, candidate.face_id) else {
		return SystemTextFontProbeResult::SkippedAfterProbe;
	};

	if !selected.is_empty()
		&& !coverage_adds_new_codepoints(covered_codepoints, &coverage_codepoints)
	{
		return SystemTextFontProbeResult::SkippedNoCoverage;
	}

	let Some(font) = build_system_text_font(database, candidate.face_id) else {
		return SystemTextFontProbeResult::SkippedAfterProbe;
	};

	selected.push(font);
	selected_face_ids.insert(candidate.face_id);
	selected_families.insert(candidate.family_name.clone());

	merge_coverage_codepoints(covered_codepoints, &coverage_codepoints);

	SystemTextFontProbeResult::Selected
}

fn load_system_text_coverage(database: &Database, face_id: ID) -> Option<UnicodeCoverage> {
	database.with_face_data(face_id, font_coverage).flatten()
}

fn font_coverage(font_bytes: &[u8], face_index: u32) -> Option<UnicodeCoverage> {
	let font = FontRef::from_index(font_bytes, face_index).ok()?;
	let cmap = font.cmap().ok()?;
	// The iterator uses an exclusive upper bound for format 12 and 13 ranges.
	let limits = CmapIterLimits {
		max_char: u32::from(char::MAX) + 1,
		..CmapIterLimits::default_for_font(&font)
	};
	let mut code_points = Vec::new();
	let mut has_legacy_map = false;

	for record in cmap.encoding_records() {
		let Ok(table) = record.subtable(cmap.offset_data()) else {
			continue;
		};
		let unicode = match (record.platform_id(), record.encoding_id()) {
			(PlatformId::Unicode, _) | (PlatformId::Windows, 1) => true,
			(PlatformId::Windows, 10) => matches!(table.format(), 12 | 13),
			_ => false,
		};

		if !unicode {
			continue;
		}

		if let CmapSubtable::Format0(bytes) = table {
			// Format 0 has a fixed array of 256 glyph IDs and no mapping iterator.
			code_points.extend(
				(0_u32..)
					.zip(bytes.glyph_id_array())
					.filter_map(|(code, &id)| (id != 0).then_some(code)),
			);
		} else if matches!(table, CmapSubtable::Format2(_)) {
			has_legacy_map = true;
		} else {
			code_points.extend(table.iter_with_limits(limits).map(|(code, _)| code));
		}
	}

	// read-fonts has no format 2 iterator. Ask the renderer only for these legacy faces.
	if has_legacy_map && let Some(renderer) = parse_text_font(font_bytes, face_index) {
		code_points.extend(renderer.chars().keys().copied().map(u32::from));
	}

	compress_codepoints_into_coverage(code_points)
}

fn primary_family_name(face: &FaceInfo) -> Option<String> {
	Some(face.families.first()?.0.clone())
}

fn build_system_text_font(database: &Database, face_id: ID) -> Option<SystemTextFont> {
	database
		.with_face_data(face_id, |font_bytes, face_index| {
			Some(SystemTextFont {
				font_data: Arc::new(SystemTextFontData {
					bytes: Arc::new(font_bytes.to_vec()),
					index: face_index,
				}),
			})
		})
		.flatten()
}

fn compress_codepoints_into_coverage(mut code_points: Vec<u32>) -> Option<UnicodeCoverage> {
	if code_points.is_empty() {
		return None;
	}

	code_points.sort_unstable();
	code_points.dedup();

	let mut coverage = Vec::new();
	let mut start = code_points[0];
	let mut end = code_points[0];

	for code_point in code_points.into_iter().skip(1) {
		if code_point <= end.saturating_add(1) {
			end = code_point;

			continue;
		}

		push_coverage_range(&mut coverage, UnicodeCoverageRange { start, end });

		start = code_point;
		end = code_point;
	}

	push_coverage_range(&mut coverage, UnicodeCoverageRange { start, end });

	Some(coverage)
}

fn push_coverage_range(coverage: &mut UnicodeCoverage, range: UnicodeCoverageRange) {
	if let Some(last_range) = coverage.last_mut()
		&& range.start <= last_range.end.saturating_add(1)
	{
		last_range.end = last_range.end.max(range.end);

		return;
	}

	coverage.push(range);
}

fn coverage_adds_new_codepoints(
	covered_codepoints: &UnicodeCoverage,
	candidate_codepoints: &UnicodeCoverage,
) -> bool {
	let mut covered_index = 0;

	for candidate_range in candidate_codepoints {
		while covered_index < covered_codepoints.len()
			&& covered_codepoints[covered_index].end < candidate_range.start
		{
			covered_index += 1;
		}

		let mut uncovered_start = candidate_range.start;
		let mut scan_index = covered_index;

		while scan_index < covered_codepoints.len()
			&& covered_codepoints[scan_index].start <= candidate_range.end
		{
			let covered_range = covered_codepoints[scan_index];

			if covered_range.start > uncovered_start {
				return true;
			}

			uncovered_start = covered_range.end.saturating_add(1);

			if uncovered_start > candidate_range.end {
				break;
			}

			scan_index += 1;
		}

		if uncovered_start <= candidate_range.end {
			return true;
		}
	}

	false
}

fn merge_coverage_codepoints(
	covered_codepoints: &mut UnicodeCoverage,
	candidate_codepoints: &UnicodeCoverage,
) {
	let mut merged = Vec::with_capacity(covered_codepoints.len() + candidate_codepoints.len());
	let mut covered_index = 0;
	let mut candidate_index = 0;

	while covered_index < covered_codepoints.len() || candidate_index < candidate_codepoints.len() {
		let next_range = match (
			covered_codepoints.get(covered_index).copied(),
			candidate_codepoints.get(candidate_index).copied(),
		) {
			(Some(covered_range), Some(candidate_range))
				if covered_range.start <= candidate_range.start =>
			{
				covered_index += 1;

				covered_range
			},
			(Some(_), Some(candidate_range)) => {
				candidate_index += 1;

				candidate_range
			},
			(Some(covered_range), None) => {
				covered_index += 1;

				covered_range
			},
			(None, Some(candidate_range)) => {
				candidate_index += 1;

				candidate_range
			},
			(None, None) => break,
		};

		push_coverage_range(&mut merged, next_range);
	}

	*covered_codepoints = merged;
}

#[cfg(test)]
mod tests {
	use crate::system_fonts::{SystemTextFontProbeResult, UnicodeCoverage, UnicodeCoverageRange};

	#[test]
	fn coverage_keeps_renderable_format_two_glyphs() {
		// A format 2 cmap maps 'A' to glyph 1 through its single-byte subheader.
		let mut cmap = vec![0_u8; 12 + 528];

		cmap[..18].copy_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 12, 0, 2, 2, 16, 0, 0]);
		cmap[530..].copy_from_slice(&[0, 65, 0, 1, 0, 0, 0, 2, 0, 1]);

		// Minimal metrics and empty outlines suffice for the renderer to read the mapping.
		let mut head = vec![0_u8; 54];
		let mut hhea = vec![0_u8; 36];
		let mut maxp = vec![0_u8; 32];

		head[12..16].copy_from_slice(&0x5f0f_3cf5_u32.to_be_bytes());
		head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
		hhea[34..].copy_from_slice(&1_u16.to_be_bytes());
		maxp[..6].copy_from_slice(&[0, 1, 0, 0, 0, 2]);

		let tables = [
			(b"cmap", cmap),
			(b"glyf", vec![0; 4]),
			(b"head", head),
			(b"hhea", hhea),
			(b"hmtx", vec![0; 6]),
			(b"loca", vec![0; 6]),
			(b"maxp", maxp),
		];
		let mut data = vec![0, 1, 0, 0, 0, 7, 0, 64, 0, 2, 0, 48];

		data.resize(12 + 16 * tables.len(), 0);

		for (index, (tag, table)) in tables.into_iter().enumerate() {
			let entry = 12 + 16 * index;
			let offset = u32::try_from(data.len()).expect("fixture offset");
			let length = u32::try_from(table.len()).expect("fixture length");

			data[entry..entry + 4].copy_from_slice(tag);
			data[entry + 8..entry + 12].copy_from_slice(&offset.to_be_bytes());
			data[entry + 12..entry + 16].copy_from_slice(&length.to_be_bytes());
			data.extend(table);
			data.resize(data.len().next_multiple_of(4), 0);
		}

		assert_eq!(
			super::font_coverage(&data, 0),
			Some(vec![UnicodeCoverageRange { start: 65, end: 65 }])
		);
	}

	#[test]
	fn coverage_includes_the_last_unicode_codepoint() {
		// A single-table font with a Windows full-repertoire format 13 map.
		let last = u32::from(char::MAX);
		let words = [
			0x0001_0000_u32,
			0x0001_0010,
			0,
			u32::from_be_bytes(*b"cmap"),
			0,
			28,
			40,
			1,
			0x0003_000a,
			12,
			0x000d_0000,
			28,
			0,
			1,
			last,
			last,
			1,
		];
		let data = words.map(u32::to_be_bytes);

		assert_eq!(
			super::font_coverage(data.as_flattened(), 0),
			Some(vec![UnicodeCoverageRange { start: last, end: last }])
		);
		assert!(super::font_coverage(data.as_flattened(), 1).is_none());
	}

	#[test]
	fn coverage_tracks_arbitrary_script_codepoints() {
		let mut coverage = UnicodeCoverage::new();

		super::push_coverage_range(
			&mut coverage,
			UnicodeCoverageRange { start: u32::from('ᚠ'), end: u32::from('ᚠ') },
		);
		super::push_coverage_range(
			&mut coverage,
			UnicodeCoverageRange { start: u32::from('𐓐'), end: u32::from('𐓐') },
		);

		assert_eq!(
			coverage,
			vec![
				UnicodeCoverageRange { start: u32::from('ᚠ'), end: u32::from('ᚠ') },
				UnicodeCoverageRange { start: u32::from('𐓐'), end: u32::from('𐓐') },
			]
		);
	}

	#[test]
	fn coverage_adds_new_codepoints_within_same_unicode_page() {
		let candidate_codepoints =
			vec![UnicodeCoverageRange { start: u32::from('z'), end: u32::from('z') }];
		let mut covered_codepoints =
			vec![UnicodeCoverageRange { start: u32::from('A'), end: u32::from('A') }];

		assert!(super::coverage_adds_new_codepoints(&covered_codepoints, &candidate_codepoints,));

		super::merge_coverage_codepoints(&mut covered_codepoints, &candidate_codepoints);

		assert_eq!(
			covered_codepoints,
			vec![
				UnicodeCoverageRange { start: u32::from('A'), end: u32::from('A') },
				UnicodeCoverageRange { start: u32::from('z'), end: u32::from('z') }
			]
		);
		assert!(!super::coverage_adds_new_codepoints(&covered_codepoints, &candidate_codepoints,));
	}

	#[test]
	fn system_text_probe_count_advances_when_coverage_was_loaded() {
		let probe_count =
			super::next_system_text_probe_count(3, SystemTextFontProbeResult::Selected);

		assert_eq!(probe_count, 4);
		assert!(super::system_text_probe_budget_exhausted(super::MAX_SYSTEM_TEXT_COVERAGE_PROBES));
	}

	#[test]
	fn system_text_probe_count_ignores_unprobed_candidates() {
		let probe_count =
			super::next_system_text_probe_count(3, SystemTextFontProbeResult::SkippedUnprobed);

		assert_eq!(probe_count, 3);
	}

	#[test]
	fn system_text_probe_count_advances_on_no_coverage_fonts() {
		let probe_count =
			super::next_system_text_probe_count(3, SystemTextFontProbeResult::SkippedNoCoverage);

		assert_eq!(probe_count, 4);
	}

	#[test]
	fn system_text_probe_count_advances_after_failed_probe_attempts() {
		let probe_count =
			super::next_system_text_probe_count(3, SystemTextFontProbeResult::SkippedAfterProbe);

		assert_eq!(probe_count, 4);
	}
}
