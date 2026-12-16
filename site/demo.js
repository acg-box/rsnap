const video = document.querySelector('#demo video');
const navigation = document.querySelector('.demo-chapters');
const chapterList = navigation.querySelector('ol');
const chapterTrack = video.querySelector('track[kind="chapters"]');

// The silent walkthrough uses captions for instructions, including shortcuts.
video.querySelector('track[kind="captions"]').track.mode = 'showing';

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

for (const link of document.querySelectorAll('a[href="#edit"], a[href="#demo"]')) {
	link.addEventListener('click', (event) => {
		if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
		void document.querySelector(link.hash + ' video').play().catch(() => {});
	});
}

function showChapters() {
	const chapters = Array.from(chapterTrack.track.cues ?? []);
	if (!chapters.length) return;

	const fragments = chapterTrack.dataset.fragments.split(' ');
	const links = chapters.map((chapter, index) => {
		const link = document.createElement('a');
		link.href = `#demo-${fragments[index]}`;

		const start = Math.round(chapter.startTime);
		const minutes = Math.floor(start / 60);
		const seconds = String(start % 60).padStart(2, '0');
		const timestamp = document.createElement('span');
		timestamp.className = 'demo-chapter-time';
		timestamp.setAttribute('aria-hidden', 'true');
		timestamp.textContent = `${minutes}:${seconds}`;

		link.append(timestamp, chapter.text);
		link.addEventListener('keydown', (event) => {
			if (event.key !== ' ') return;
			event.preventDefault();
			if (!event.repeat) link.click();
		});
		link.addEventListener('click', (event) => {
			if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
			event.preventDefault();
			if (location.hash !== link.hash) history.pushState(null, '', link.hash);
			video.currentTime = chapter.startTime;
			syncActiveChapter();
			void video.play().catch(() => {});

			if (event.detail > 0 && video.getBoundingClientRect().top < 0) {
				video.scrollIntoView({ block: 'nearest' });
			}
		});

		const item = document.createElement('li');
		item.id = link.hash.slice(1);
		item.append(link);
		chapterList.append(item);
		return link;
	});

	let activeIndex = -1;
	function syncActiveChapter() {
		const index = chapters.findLastIndex((chapter) => chapter.startTime <= video.currentTime);
		if (index === activeIndex) return;

		links[activeIndex]?.removeAttribute('aria-current');
		links[index]?.setAttribute('aria-current', 'true');
		activeIndex = index;
	}

	function openChapter() {
		const index = links.findIndex((link) => link.hash === location.hash);
		if (index < 0) return;

		// A shared link should load the selected frame without starting playback.
		video.preload = 'auto';
		video.currentTime = chapters[index].startTime;
		syncActiveChapter();
		video.closest('#demo').scrollIntoView();
	}

	video.addEventListener('play', syncActiveChapter);
	video.addEventListener('seeked', syncActiveChapter);
	video.addEventListener('timeupdate', syncActiveChapter);
	navigation.hidden = false;
	window.addEventListener('hashchange', openChapter);
	openChapter();
}

if (chapterTrack.readyState === HTMLTrackElement.LOADED) {
	showChapters();
} else {
	chapterTrack.addEventListener('load', showChapters, { once: true });
	chapterTrack.track.mode = 'hidden';
}
