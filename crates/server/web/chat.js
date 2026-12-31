'use strict';

const NEAR_END = 80;

let chats = [];
/** The open chat, or null for a new one. */
let chat = null;
/** Kept over redraws, so that nothing typed is lost. */
let draft = null;
/** Project whose memories a new chat uses; empty for none. */
let project = '';
let following = 0;

/** Text of the model as text and code blocks. Never links, pictures or HTML:
 *  a text could use them to send something out. */
function written(text) {
  const parts = text.split(/^```[^\n]*\n?/m);
  return parts
    .map((part, i) => (i % 2 ? make('pre', { tabindex: '0' }, part.replace(/\n$/, '')) : part.trim()))
    .filter(Boolean)
    .map((part) => (typeof part === 'string' ? make('p', null, part) : part));
}

function fill(node, message) {
  const t = TEXT[lang];
  const note = { cut: t.cut, stopped: t.halted, failed: t.answerFailed }[message.state];
  const { sources } = message;
  const works = message.actions.some((a) => ['waiting', 'running'].includes(a.state));
  // `follow` brings the news of a decision; an answer that ended has none.
  const changed = async () => {
    if (message.state !== 'running') await openChat(chat.id);
  };
  node.replaceChildren(
    ...withActions(message, changed),
    ...(message.state === 'running' && (chat.agent ? !works : !message.text) ? [make('p', { class: 'note' }, t.waiting)] : []),
    ...(note ? [make('p', { class: 'note' }, note, message.error ? make('small', null, t.answerErrors[message.error] ?? message.error) : null)] : []),
    ...(sources.length
      ? [
          make(
            'details',
            null,
            make('summary', null, t.sources(sources.length)),
            make('ul', null, ...sources.map((title) => make('li', null, title))),
          ),
        ]
      : []),
  );
}

async function openChat(id) {
  chat = id === null ? null : await ask('GET', `/api/chats/${id}`);
  draw();
  follow();
}

/** Bring what the server has written since, until the answer has ended. */
async function follow() {
  const mine = ++following;
  const message = chat?.messages.at(-1);
  if (message?.state !== 'running') return;
  let next = new TextEncoder().encode(message.text).length;
  let failures = 0;
  let before = '';
  while (mine === following) {
    try {
      const news = await ask('GET', `/api/messages/${message.id}/${next}`);
      if (mine !== following) return;
      failures = 0;
      next = news.next;
      message.text += news.text;
      message.state = news.state;
      message.error = news.error;
      const now = JSON.stringify([news.actions, news.output]);
      const acted = now !== before;
      before = now;
      message.actions = news.actions;
      message.output = news.output;
      const waits = news.actions.some((a) => a.state === 'waiting');
      document.title = waits ? `(!) ${TEXT[lang].waitsForYou}` : 'Cortex Server';
      const row = chats.find((c) => c.id === chat.id);
      if (row && row.waits !== waits) {
        row.waits = waits;
        if (waits) say(TEXT[lang].waitsForYou);
      }
      const node = document.getElementById(`m${message.id}`);
      if (node && (news.text || acted || news.state !== 'running')) {
        const log = node.parentElement;
        const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < NEAR_END;
        fill(node, message);
        if (atEnd) log.scrollTop = log.scrollHeight;
      }
      if (news.state !== 'running') {
        say(news.state === 'done' ? TEXT[lang].answered : node?.querySelector('.note')?.firstChild.textContent ?? '');
        if (view === 'chat') draw();
        return;
      }
    } catch (error) {
      if (mine !== following) return;
      // The computer may have slept; give up after a while.
      failures += 1;
      if (!(error instanceof TypeError) || failures > 10) {
        say(reason(error));
        draw();
        return;
      }
    }
    await new Promise((done) => setTimeout(done, 300 * (failures + 1)));
  }
}

async function sendDraft() {
  const text = draft.value.trim();
  if (!text || chat?.messages.at(-1)?.state === 'running') return;
  const sent = await ask('POST', '/api/chats', { chat: chat?.id, project, agent: agentChosen, text });
  draft.value = '';
  chats = (await ask('GET', '/api/chats')).chats;
  await openChat(sent.chat);
  draft.focus();
}

function chatList() {
  const t = TEXT[lang];
  return make(
    'nav',
    { class: 'chats', 'aria-label': t.chats },
    make(
      'button',
      {
        type: 'button',
        onclick: action(async () => {
          await openChat(null);
          draft?.focus();
        }),
      },
      t.newChat,
    ),
    ...chats.map((row) => {
      const attributes = { type: 'button', class: 'quiet', title: row.title, onclick: action(() => openChat(row.id)) };
      if (row.id === chat?.id) attributes['aria-current'] = 'true';
      return make('button', attributes, row.waits ? make('span', { class: 'waits' }, `${t.waitsShort} `) : null, row.taskBy ? make('small', null, `${t.taskFrom(row.taskBy)} `) : null, row.title);
    }),
  );
}

function projectChoice() {
  const t = TEXT[lang];
  if (!state.projects.length) return null;
  const select = make(
    'select',
    { id: 'project' },
    make('option', { value: '' }, t.noProject),
    ...state.projects.map((p) => make('option', { value: p.id }, p.name)),
  );
  select.value = project;
  select.addEventListener('change', () => (project = select.value));
  return make('div', null, make('label', { for: 'project' }, t.projectLabel), select, make('p', { class: 'note' }, t.projectText));
}

function deleteButton() {
  const t = TEXT[lang];
  let sure = false;
  return make(
    'button',
    {
      type: 'button',
      class: 'quiet danger',
      onclick: action(async (button) => {
        if (!sure) {
          sure = true;
          button.textContent = t.sureDelete;
          return;
        }
        await ask('DELETE', `/api/chats/${chat.id}`);
        chats = chats.filter((row) => row.id !== chat.id);
        await openChat(null);
      }),
    },
    t.deleteChat,
  );
}

function composer() {
  const t = TEXT[lang];
  if (!draft) {
    draft = make('textarea', { id: 'draft', rows: '3' });
    draft.addEventListener('keydown', (event) => {
      if (event.key !== 'Enter' || event.shiftKey || event.isComposing) return;
      event.preventDefault();
      document.getElementById('send')?.click();
    });
  }
  draft.placeholder = t.write;
  draft.setAttribute('aria-label', t.write);
  const last = chat?.messages.at(-1);
  const button =
    last?.state === 'running'
      ? make(
          'button',
          {
            type: 'button',
            class: 'quiet',
            onclick: action(() => ask('POST', `/api/messages/${last.id}/stop`).catch((error) => {
              // It ended in the same moment.
              if (error.message !== 'not_found') throw error;
            })),
          },
          t.stopAnswer,
        )
      : make('button', { type: 'button', id: 'send', onclick: action(sendDraft) }, t.send);
  return make('div', { class: 'composer' }, draft, button);
}

function drawChat() {
  const t = TEXT[lang];
  // The place in the text stays when the same chat is drawn again.
  const old = main.querySelector('.log');
  const same = old && old.dataset.chat === String(chat?.id);
  const place = same && old.scrollHeight - old.scrollTop - old.clientHeight > NEAR_END ? old.scrollTop : null;
  const hadFocus = document.activeElement === draft && draft !== null;
  if (!state.model && !chat) {
    main.replaceChildren(
      ...(chats.length ? [chatList()] : []),
      make(
        'section',
        { class: 'empty' },
        make('h2', null, t.noModelTitle),
        make('p', null, t.noModelText),
        make('button', { type: 'button', onclick: () => show('server') }, t.connect),
      ),
    );
    return;
  }
  const log = make(
    'div',
    { class: 'log', 'data-chat': String(chat?.id), role: 'region', 'aria-label': chat?.title ?? t.newChat, tabindex: '0' },
    ...(chat
      ? [
          chat.leftOut ? make('p', { class: 'note' }, t.leftOut) : null,
          ...chat.messages.map((message) => {
            const node = make('article', { id: `m${message.id}`, class: message.role });
            fill(node, message);
            return node;
          }),
        ]
      : [make('div', { class: 'empty' }, make('h2', null, t.ask), make('p', null, t.askText(state.model.name, state.model.far)), agentChoice(), projectChoice())]),
  );
  main.replaceChildren(
    chatList(),
    make(
      'section',
      { class: 'talk' },
      chat ? make('div', { class: 'row' }, make('div', { class: 'title' }, make('h2', null, chat.title), chat.agent || chat.project ? make('small', null, [chat.taskBy && t.taskFrom(chat.taskBy), chat.agent && t.withAgent, chat.project && t.withProject(chat.project)].filter(Boolean).join(' · ')) : null), deleteButton()) : null,
      log,
      state.model
        ? composer()
        : make('button', { type: 'button', onclick: () => show('server') }, t.connect),
    ),
  );
  log.scrollTop = place ?? log.scrollHeight;
  if (hadFocus) draft.focus();
}
