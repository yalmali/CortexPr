'use strict';

const NOTICES_EVERY = 15000;
const bell = document.getElementById('bell');

let notices = null;
/** Typed, but not saved yet. */
let signAddress = null;
let noticeTimer = 0;
/** The newest one that the desktop was told about. */
let told = null;

function forgetNotices() {
  notices = null;
  signAddress = null;
  told = null;
  clearTimeout(noticeTimer);
}

const noticeText = (n) => TEXT[lang].noticeKinds[n.kind]?.(n.detail, n.target && when(n.target)) ?? n.detail;

function drawBell() {
  const t = TEXT[lang];
  const count = notices?.notices.filter((n) => !n.seen).length ?? 0;
  bell.hidden = !state || Boolean(state.person);
  bell.textContent = count ? `🔔 ${count}` : '🔔';
  bell.setAttribute('aria-label', count ? t.newNotices(count) : t.notices);
  if (view === 'notices') bell.setAttribute('aria-current', 'page');
  else bell.removeAttribute('aria-current');
}

/** Ask now and then while the page is open, also in the background. */
async function watchNotices() {
  clearTimeout(noticeTimer);
  if (!state || state.person) return;
  try {
    const fresh = await ask('GET', '/api/notices');
    const known = told ?? fresh.notices[0]?.id ?? 0;
    const news = fresh.notices.filter((n) => n.id > known && !n.seen);
    const isNew = JSON.stringify(fresh.notices) !== JSON.stringify(notices?.notices);
    told = Math.max(known, fresh.notices[0]?.id ?? 0);
    notices = fresh;
    if (news.length) {
      say(noticeText(news[0]));
      if (document.hidden && window.Notification?.permission === 'granted') {
        for (const n of news.slice(0, 3)) new Notification('Cortex', { body: noticeText(n), tag: `cortex${n.id}`, icon: '/icon.png' });
      }
    }
    drawBell();
    if (isNew && view === 'notices') draw();
  } catch (error) {
    if (!state) return draw();
  }
  noticeTimer = setTimeout(watchNotices, NOTICES_EVERY);
}

/** Where a notice leads. */
function goToNotice(n) {
  return async () => {
    if (n.kind === 'news_important') {
      openItem = await ask('GET', `/api/items/${n.target}`);
      await list({ source: openItem.source, search: openItem.title });
      openItem = await ask('GET', `/api/items/${n.target}`);
      show('news');
    } else if (n.kind === 'mail_important') {
      const item = await ask('GET', `/api/items/${n.target}`);
      await listMail({ source: item.source, search: item.title });
      openLetter = item;
      show('mail');
    } else if (n.kind === 'mail_broken') {
      openBox = n.target;
      show('mail');
    } else if (n.kind === 'tools_new' || n.kind === 'tools_broken') {
      openProgram = n.target;
      show('tools');
    } else if (n.kind === 'draft') show('mail');
    else if (n.kind === 'update_failed') show('server');
    else if (n.kind === 'source_broken') {
      openSource = n.target;
      sources = null;
      show('news');
    } else if (n.kind === 'event_soon' || n.kind === 'job_missed') show('calendar');
    else if (['change_waits', 'change_failed', 'decision_proposed'].includes(n.kind)) {
      await loadProjects(n.target);
      show('projects');
    } else if (n.target) await showChat(n.target);
    else show(n.kind === 'job_failed' ? 'calendar' : 'news');
  };
}

function noticeRow(n) {
  const t = TEXT[lang];
  // A proposal is a feed or a job; the page of it cannot be known here.
  const open = n.kind === 'proposed' ? [button(t.news, async () => show('news')), button(t.jobs, async () => show('calendar'))] : [button(t.open, goToNotice(n))];
  return make('li', null, make('div', null, n.seen ? noticeText(n) : make('strong', null, noticeText(n)), make('small', null, when(n.at))), make('div', { class: 'actions' }, ...open));
}

function drawNotices() {
  const t = TEXT[lang];
  if (!notices) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    watchNotices();
    return;
  }
  const typed = signAddress ?? notices.address;
  const asks = window.Notification && Notification.permission === 'default';
  main.replaceChildren(
    make(
      'section',
      null,
      make(
        'div',
        { class: 'row' },
        make('h2', null, t.notices),
        notices.notices.some((n) => !n.seen)
          ? button(t.markSeen, async () => {
              await ask('POST', '/api/notices/seen', { last: notices.notices[0].id });
              await watchNotices();
            })
          : null,
      ),
      notices.notices.length ? make('ul', null, ...notices.notices.map(noticeRow)) : make('p', null, t.noNotices),
    ),
    make(
      'section',
      null,
      make('h2', null, t.elsewhere),
      make('p', null, asks || window.Notification?.permission === 'granted' ? t.desktopNotices : t.desktopNoticesNo),
      asks
        ? make(
            'div',
            { class: 'actions' },
            button(t.allowNotices, async () => {
              await Notification.requestPermission();
              draw();
            }),
          )
        : null,
      make('p', null, t.signText),
      ...field('sign-address', t.signAddress, typed, { placeholder: 'https://ntfy.sh/…' }, (value) => (signAddress = value)),
      notices.problem ? make('p', { class: 'wrong' }, t.signProblem(notices.problem)) : null,
      button(t.save, async () => {
        const address = (signAddress ?? notices.address).trim();
        await ask('POST', '/api/notices/address', { address });
        signAddress = null;
        await watchNotices();
        say(address ? t.signSent : t.saved);
        draw();
      }),
    ),
  );
}

bell.addEventListener('click', () => show('notices'));
