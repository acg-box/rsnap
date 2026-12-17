const preview = document.querySelector('.scroll-preview video');
const videos = document.querySelectorAll('video');
const controls = document.querySelector('#clip-controls');

for (const video of videos) {
	video.addEventListener('play', () => {
		for (const other of videos) {
			if (other !== video) other.pause();
		}
	});
}

// Keep the controls below the clips so they never cover the recorded toolbar.
for (const figure of document.querySelectorAll('.scroll-preview, .edit-preview')) {
	const video = figure.querySelector('video');
	const bar = figure.querySelector('figcaption');
	const button = bar.querySelector('button');
	bar.append(controls.content.cloneNode(true));
	const sound = bar.querySelector('.sound');
	const captions = bar.querySelector('.captions');
	const track = video.querySelector('track').track;
	const label = video === preview ? '7s preview' : '12s edit';

	function toggle() {
		if (!video.paused) video.pause();
		else video.play().catch(() => { video.controls = true; });
	}

	function update() {
		const action = video.ended ? 'Replay' : video.paused ? 'Play' : 'Pause';
		button.textContent = action + ' ' + label;
		sound.title = video.muted ? 'Unmute' : 'Mute';
		sound.setAttribute('aria-label', sound.title);
		sound.classList.toggle('muted', video.muted);
		captions.setAttribute('aria-pressed', String(track.mode === 'showing'));
	}

	video.controls = false;
	button.hidden = false;
	update();
	button.addEventListener('click', toggle);
	video.addEventListener('click', toggle);
	sound.addEventListener('click', () => { video.muted = !video.muted; });
	captions.addEventListener('click', () => {
		track.mode = track.mode === 'showing' ? 'disabled' : 'showing';
	});
	video.textTracks.addEventListener('change', update);
	for (const event of ['play', 'pause', 'ended', 'volumechange']) {
		video.addEventListener(event, update);
	}
}
