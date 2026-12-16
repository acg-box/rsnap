const preview = document.querySelector('.scroll-preview video');
const toggle = document.querySelector('.scroll-preview button');
const videos = document.querySelectorAll('video');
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
	toggle.textContent = 'Pause preview';
});
preview.addEventListener('pause', () => {
	toggle.textContent = preview.ended ? 'Replay preview' : 'Play preview';
});
for (const video of videos) {
	video.addEventListener('play', () => {
		for (const other of videos) {
			if (other !== video) other.pause();
		}
	});
}
reducedMotion.addEventListener('change', () => preview.pause());

if (!reducedMotion.matches && !location.hash) playPreview();
