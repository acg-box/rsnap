const preview = document.querySelector('.scroll-preview video');
const videos = document.querySelectorAll('video');

function play(video) {
	// If autoplay is blocked, the poster and play button still work.
	void video.play().catch(() => {});
}

for (const video of videos) {
	video.addEventListener('play', () => {
		for (const other of videos) {
			if (other !== video) other.pause();
		}
	});
}

// Keep controls below the silent clips so they never cover the instructions.
for (const figure of document.querySelectorAll('.scroll-preview, .edit-preview')) {
	const video = figure.querySelector('video');
	const button = figure.querySelector('button');
	const label = video === preview ? '7s preview' : '12s edit';
	const toggle = () => (video.paused ? play(video) : video.pause());
	const update = () => {
		const action = video.ended ? 'Replay' : video.paused ? 'Play' : 'Pause';
		button.textContent = action + ' ' + label;
	};

	video.controls = false;
	button.hidden = false;
	update();
	button.addEventListener('click', toggle);
	video.addEventListener('click', toggle);
	video.addEventListener('play', update);
	video.addEventListener('pause', update);
	video.addEventListener('ended', update);
}
