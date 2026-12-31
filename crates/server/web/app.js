'use strict';

const main = document.getElementById('main');
const message = document.getElementById('message');
const tabs = document.getElementById('tabs');
const languageButton = document.getElementById('language');
const stored = localStorage.getItem('language');
let lang = stored in TEXT ? stored : navigator.language.startsWith('tr') ? 'tr' : 'en';
let state = null;
let view = 'chat';
let link = null;
let linkRefused = false;
let messageTimer = 0;

/** Text always becomes a text node, never markup. */
function make(tag, attributes, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes ?? {})) {
    if (name === 'onclick') node.addEventListener('click', value);
    else node.setAttribute(name, value);
  }
  node.append(...children.filter((c) => c !== null && c !== undefined));
  return node;
}

function say(text) {
  message.textContent = text;
  clearTimeout(messageTimer);
  messageTimer = setTimeout(() => (message.textContent = ''), 6000);
}

/** Nothing of the owner stays on a page that is signed out. */
function forget() {
  localStorage.removeItem('secret');
  state = null;
  link = null;
  forgetFiles();
  forgetMachine();
  forgetAgent();
  forgetCalendar();
  forgetNews();
  forgetMail();
  forgetTools();
  forgetHealth();
  forgetNotices();
  forgetProjects();
  chats = [];
  chat = null;
  draft = null;
  following += 1;
}

async function ask(method, path, body) {
  const headers = { 'Content-Type': 'application/json' };
  const secret = localStorage.getItem('secret');
  if (secret) headers.Authorization = `Bearer ${secret}`;
  // A piece of a file goes as it is.
  const sent = body instanceof Blob ? body : body && JSON.stringify(body);
  const answer = await fetch(path, { method, headers, body: sent });
  const data = await answer.json();
  if (answer.status === 401 && data.error === 'sign_in') {
    forget();
  }
  if (!answer.ok) throw Object.assign(new Error(data.error), { detail: data.detail ?? data.files?.join(', ') });
  return data;
}

function browserName() {
  const agent = navigator.userAgent;
  const browser = ['Edg', 'OPR', 'Firefox', 'Chrome', 'Safari'].find((b) => agent.includes(b));
  const names = { Edg: 'Edge', OPR: 'Opera' };
  const system = ['Android', 'iPhone', 'iPad', 'Windows', 'Mac', 'Linux'].find((s) => agent.includes(s));
  return [names[browser] ?? browser, system].filter(Boolean).join(', ') || '?';
}

function when(ms) {
  return new Date(ms).toLocaleString(lang, { dateStyle: 'medium', timeStyle: 'short' });
}

function duration(seconds) {
  const [value, unit] =
    seconds < 3600
      ? [Math.max(1, Math.floor(seconds / 60)), 'minute']
      : seconds < 86400
        ? [Math.floor(seconds / 3600), 'hour']
        : [Math.floor(seconds / 86400), 'day'];
  return new Intl.NumberFormat(lang, { style: 'unit', unit, unitDisplay: 'long' }).format(value);
}

function reason(error) {
  const t = TEXT[lang];
  if (error instanceof TypeError) return t.gone;
  const known = { ...t.fileErrors, ...t.agentErrors, ...t.dailyErrors, ...t.projectErrors, too_long: t.tooLong, limit: t.limitReached, address: t.addressWrong, no_server: t.noServer, no_price: t.noPrice, amount: t.amountWrong, busy: t.busy, key: t.keyWrong, not_here: t.notHere, no_program: t.noProgram };
  const text = known[error.message];
  return [text, error.detail && (text ? `(${error.detail})` : error.detail)].filter(Boolean).join(' ') || t.failed;
}

/** Run an action of a button; the button waits, a failure is said. */
function action(work) {
  return async (event) => {
    const button = event.currentTarget;
    button.disabled = true;
    message.textContent = '';
    try {
      await work(button);
    } catch (error) {
      say(reason(error));
      draw();
    } finally {
      button.disabled = false;
    }
  };
}

async function load() {
  if (localStorage.getItem('secret')) {
    const fresh = await ask('GET', '/api/state');
    // Another person sees the shared projects and nothing else.
    if (!fresh.person) chats = (await ask('GET', '/api/chats')).chats;
    state = fresh;
    if (state.person) view = 'projects';
    await tellLanguage();
    watchNotices();
  }
  draw();
}

/** The notes on news and the signs for a phone use the language of the page. */
async function tellLanguage() {
  if (!state || state.person || state.language === lang) return;
  await ask('POST', '/api/language', { language: lang });
  state.language = lang;
}

function tab(name, title) {
  const attributes = { type: 'button', class: 'quiet', onclick: () => show(name) };
  if (view === name) attributes['aria-current'] = 'page';
  return make('button', attributes, title);
}

function show(name) {
  view = name;
  // Another device may have changed it since.
  if (name === 'server') {
    agent = null;
    update = null;
  }
  if (name === 'calendar') calendar = null;
  if (name === 'news') sources = null;
  if (name === 'mail') post = null;
  if (name === 'tools') programs = null;
  if (name === 'health') body = null;
  if (name === 'projects') shared = null;
  draw();
}

function draw() {
  const t = TEXT[lang];
  document.documentElement.lang = lang;
  languageButton.textContent = t.other;
  languageButton.lang = lang === 'tr' ? 'en' : 'tr';
  document.body.className = state ? view : '';
  tabs.replaceChildren(...(state && !state.person ? [tab('chat', t.chat), tab('projects', t.projects), tab('calendar', t.calendar), tab('news', t.news), tab('mail', t.mail), tab('health', t.health), tab('tools', t.toolsPage), tab('files', t.files), tab('machine', t.machine), tab('server', state.newer ? `${t.server} •` : t.server)] : []));
  drawBell();
  if (state) {
    ({ chat: drawChat, projects: drawProjects, calendar: drawCalendar, news: drawNews, mail: drawMail, health: drawHealth, tools: drawTools, notices: drawNotices, files: drawFiles, machine: drawMachine, server: drawServer })[view]();
    return;
  }
  main.replaceChildren(
    make(
      'section',
      null,
      make('h2', null, t.signInTitle),
      linkRefused ? make('p', null, t.linkOld) : null,
      make('p', null, t.signInText),
    ),
  );
}

languageButton.addEventListener('click', () => {
  lang = lang === 'tr' ? 'en' : 'tr';
  localStorage.setItem('language', lang);
  draw();
  tellLanguage().catch(() => {});
});

async function start() {
  const found = location.hash.match(/^#link=([0-9a-f]{64})$/);
  // Gone from the address bar and the history before anything else.
  if (location.hash) history.replaceState(null, '', '/');
  if (found && !localStorage.getItem('secret')) {
    try {
      const made = await ask('POST', '/api/sign-in', { link: found[1], name: browserName() });
      localStorage.setItem('secret', made.secret);
    } catch (error) {
      if (error instanceof TypeError) throw error;
      linkRefused = true;
    }
  }
  await load();
}

function begin() {
  start().catch((error) => {
    draw();
    if (error instanceof TypeError) say(TEXT[lang].gone);
  });
}

// A link opened in a tab that already shows this page only changes the hash.
addEventListener('hashchange', begin);
begin();
