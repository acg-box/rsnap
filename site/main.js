const preview = document.querySelector('.scroll-preview video');
const toggle = document.querySelector('.scroll-preview button');
const demo = document.querySelector('#demo video');
const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');

function playPreview() {
	// Autoplay can be blocked. The poster and play button still work.
	void preview.play().catch(() => {});
}

toggle.hidden = false;
toggle.addEventListener('click', () => {
	if (preview.paused) playPreview();
	else preview.pause();
});
preview.addEventListener('play', () => {
	demo.pause();
	toggle.textContent = 'Pause preview';
});
preview.addEventListener('pause', () => {
	toggle.textContent = preview.ended ? 'Replay preview' : 'Play preview';
});
demo.addEventListener('play', () => preview.pause());
reducedMotion.addEventListener('change', () => preview.pause());

if (!reducedMotion.matches && !location.hash) playPreview();
