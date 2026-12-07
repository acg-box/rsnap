const video = document.querySelector('#demo video');
const navigation = document.querySelector('.demo-chapters');
const chapterList = navigation.querySelector('ol');
const chapterTrack = video.querySelector('track[kind="chapters"]');

function openLinkedDisclosure(hash) {
	const target = document.getElementById(hash.slice(1));
	if (target?.parentElement instanceof HTMLDetailsElement) {
		target.parentElement.open = true;
	}
}

for (const link of document.querySelectorAll('a[href^="#"]')) {
	link.addEventListener('click', () => openLinkedDisclosure(link.hash));
}
window.addEventListener('hashchange', () => openLinkedDisclosure(location.hash));
openLinkedDisclosure(location.hash);

function showChapters() {
	const chapters = Array.from(chapterTrack.track.cues ?? []);
	if (!chapters.length) return;

	const buttons = chapters.map((chapter) => {
		const button = document.createElement('button');
		button.type = 'button';

		const start = Math.round(chapter.startTime);
		const minutes = Math.floor(start / 60);
		const seconds = String(start % 60).padStart(2, '0');
		const timestamp = document.createElement('span');
		timestamp.className = 'demo-chapter-time';
		timestamp.setAttribute('aria-hidden', 'true');
		timestamp.textContent = `${minutes}:${seconds}`;

		button.append(timestamp, chapter.text);
		button.addEventListener('click', (event) => {
			video.currentTime = chapter.startTime;
			syncActiveChapter();
			void video.play().catch(() => {});

			if (event.detail > 0 && video.getBoundingClientRect().top < 0) {
				video.scrollIntoView({ block: 'nearest' });
			}
		});

		const item = document.createElement('li');
		item.append(button);
		chapterList.append(item);
		return button;
	});

	let activeIndex = -1;
	function syncActiveChapter() {
		const index = chapters.findLastIndex((chapter) => chapter.startTime <= video.currentTime);
		if (index === activeIndex) return;

		buttons[activeIndex]?.removeAttribute('aria-current');
		buttons[index]?.setAttribute('aria-current', 'true');
		activeIndex = index;
	}

	video.addEventListener('play', syncActiveChapter);
	video.addEventListener('seeked', syncActiveChapter);
	video.addEventListener('timeupdate', syncActiveChapter);
	navigation.hidden = false;
}

if (chapterTrack.readyState === HTMLTrackElement.LOADED) {
	showChapters();
} else {
	chapterTrack.addEventListener('load', showChapters, { once: true });
	chapterTrack.track.mode = 'hidden';
}
