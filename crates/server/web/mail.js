'use strict';

let post = null;
let letters = null;
/** Which messages are listed. */
let lettersOf = { source: null, search: '' };
let openLetter = null;
let openBox = null;
let newBox = {};
/** What is written now; without a number it is not saved yet. */
let letter = null;

function forgetMail() {
  post = null;
  letters = null;
  lettersOf = { source: null, search: '' };
  openLetter = null;
  openBox = null;
  newBox = {};
  letter = null;
}

async function loadMail(more = false) {
  const before = more ? letters.at(-1)?.id : undefined;
  const [boxes, found] = await Promise.all([ask('GET', '/api/mail'), ask('POST', '/api/items', { kind: 'mail', ...lettersOf, before })]);
  post = boxes;
  letters = more ? [...letters, ...found.items] : found.items;
  letters.whole = found.items.length < 100;
  if (view === 'mail') draw();
}

async function listMail(what) {
  lettersOf = what;
  openLetter = null;
  await loadMail();
}

function writeTo(values) {
  letter = { source: post.mailboxes[0]?.id, to: '', cc: '', subject: '', text: '', ...values };
  draw();
  document.getElementById('f-to')?.focus();
}

function answerTo(item) {
  const quoted = item.text.split('\n').map((line) => `> ${line}`).join('\n');
  const subject = /^(re|ynt|yan):/i.test(item.title) ? item.title : `Re: ${item.title}`;
  writeTo({ source: item.source, to: item.address.replace('mailto:', ''), subject, answers: item.id, answered: item.title, text: `\n\n${item.author}, ${when(item.publishedAt ?? item.foundAt)}:\n${quoted}` });
}

function letterRow(item) {
  const t = TEXT[lang];
  const open = openLetter?.id === item.id;
  const toggle = action(async () => {
    openLetter = open ? null : await ask('GET', `/api/items/${item.id}`);
    item.seen = true;
    draw();
  });
  const important = item.noteState === 'done' && item.note.importance >= 3;
  const about = [item.author, item.sourceTitle, when(item.publishedAt ?? item.foundAt)].filter(Boolean).join(' · ');
  return make(
    'li',
    { class: 'file' },
    make('button', { type: 'button', class: item.seen ? 'name' : 'name fresh', onclick: toggle, 'aria-expanded': String(open) }, make('span', null, important ? '❗ ' : '', item.title || t.noTitle, make('small', null, about))),
    open || item.noteState === 'done' ? noteOf(item) : null,
    open ? make('p', { class: 'text' }, openLetter.text || t.textGone) : null,
    open
      ? make(
          'div',
          { class: 'actions' },
          item.address ? button(t.answerMail, async () => answerTo(openLetter), '') : null,
          openLetter.text && item.noteState !== 'waiting'
            ? button(item.noteState === 'done' ? t.readAgain : t.letRead, async () => {
                await ask('POST', `/api/items/${item.id}/read`);
                await loadMail();
                say(t.willRead);
              })
            : null,
        )
      : null,
  );
}

function letterList() {
  const t = TEXT[lang];
  const from = post.mailboxes.find((s) => s.id === lettersOf.source);
  const words = make('input', { type: 'search', placeholder: t.searchMail, 'aria-label': t.searchMail, value: lettersOf.search });
  const form = make('form', { class: 'find' }, words);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    listMail({ ...lettersOf, search: words.value.trim() }).catch((error) => say(reason(error)));
  });
  return make(
    'section',
    null,
    make('h2', null, from ? from.title : t.mail),
    make(
      'div',
      { class: 'actions' },
      letter ? null : button(t.writeMail, async () => writeTo({}), ''),
      from ? button(t.allMail, () => listMail({ source: null, search: '' })) : null,
      button(t.markSeen, async () => {
        await ask('POST', '/api/items/seen', { kind: 'mail', source: lettersOf.source });
        await loadMail();
      }),
      form,
    ),
    letters.length ? make('ul', null, ...letters.map(letterRow)) : make('p', null, t.noNews),
    letters.length && !letters.whole ? button(t.olderNews, () => loadMail(true)) : null,
  );
}

async function saveLetter() {
  const { id } = await ask('POST', '/api/drafts', letter);
  letter.id = id;
}

function letterEditor() {
  const t = TEXT[lang];
  const boxes = post.mailboxes.map((s) => make('option', { value: s.id }, s.title));
  const from = make('select', { id: 'f-from' }, ...boxes);
  from.value = String(letter.source);
  from.addEventListener('change', () => (letter.source = Number(from.value)));
  const text = input(letter, 'text', t.mailBody, { type: 'textarea' });
  text.querySelector('textarea').rows = 12;
  const send = async () => {
    const to = [letter.to, letter.cc].filter((a) => a?.trim()).join(', ');
    if (!to || !confirm(t.confirmSend(to))) return;
    const again = letter.state === 'unknown';
    await saveLetter();
    const { id } = letter;
    try {
      await ask('POST', `/api/drafts/${id}/send`, { again });
      letter = null;
      say(t.mailSent);
    } catch (error) {
      letter = null;
      say(reason(error));
    }
    await loadMail();
  };
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.writeMail),
    letter.answered ? make('p', { class: 'note' }, t.answersTo(letter.answered)) : null,
    make('div', null, make('label', { for: 'f-from' }, t.mailFrom), from),
    input(letter, 'to', t.mailTo, { inputmode: 'email' }),
    input(letter, 'cc', t.mailCc, { inputmode: 'email' }),
    input(letter, 'subject', t.mailSubject),
    text,
    make(
      'div',
      { class: 'actions' },
      button(t.sendMail, send, ''),
      button(t.saveDraft, async () => {
        await saveLetter();
        letter = null;
        await loadMail();
        say(t.saved);
      }),
      button(t.cancel, async () => {
        letter = null;
        draw();
      }),
    ),
  );
}

function draftRow(d) {
  const t = TEXT[lang];
  const waits = ['draft', 'failed', 'unknown'].includes(d.state);
  const about = [d.to, t.draftStates[d.state], d.byAgent ? t.draftByAgent : null, when(d.sentAt ?? d.at)];
  return make(
    'li',
    { class: 'file' },
    make('span', { class: 'name' }, make('span', null, d.subject || t.noTitle, make('small', null, about.filter(Boolean).join(' · ')))),
    d.problem ? make('p', { class: 'wrong' }, sourceProblem(d.problem)) : null,
    d.state === 'unknown' ? make('p', { class: 'wrong' }, t.dailyErrors.mail_unknown) : null,
    make('p', { class: 'text' }, exact(d.text.trim())),
    make(
      'div',
      { class: 'actions' },
      waits ? button(t.open, async () => writeTo({ ...d, answers: undefined, answered: d.answers }), '') : null,
      d.state === 'sending'
        ? null
        : button(
            t.remove,
            async () => {
              await ask('DELETE', `/api/drafts/${d.id}`);
              await loadMail();
            },
            'quiet danger',
          ),
    ),
  );
}

function draftSection() {
  const t = TEXT[lang];
  return make('section', null, make('h2', null, t.drafts), make('p', null, t.draftText), post.drafts.length ? make('ul', null, ...post.drafts.map(draftRow)) : make('p', null, t.noDrafts));
}

function boxRow(box) {
  const t = TEXT[lang];
  const open = openBox === box.id;
  const change = (body) => async () => {
    await ask('POST', `/api/sources/${box.id}`, body);
    await loadMail();
  };
  const about = [t.sourceStates[box.state], box.okAt ? t.lastWorked(when(box.okAt)) : null, box.unseen ? t.unseen(box.unseen) : null];
  const password = {};
  const toggle = () => {
    openBox = open ? null : box.id;
    draw();
  };
  return make(
    'li',
    { class: 'file' },
    make('button', { type: 'button', class: 'name', 'aria-expanded': String(open), onclick: toggle }, make('span', { 'aria-hidden': 'true' }, SOURCE_SIGN[box.state]), make('span', null, box.title, make('small', null, about.filter(Boolean).join(' · ')))),
    box.lastRead ? make('p', { class: 'note' }, t.lastRead(box.lastRead.title, when(box.lastRead.at))) : null,
    box.problem ? make('p', { class: 'wrong' }, sourceProblem(box.problem)) : null,
    ...(open
      ? [
          make(
            'div',
            { class: 'actions' },
            box.on
              ? button(t.checkNow, async () => {
                  await ask('POST', `/api/sources/${box.id}/check`);
                  await loadMail();
                })
              : null,
            button(t.itsMail, () => listMail({ source: box.id, search: '' })),
            button(box.on ? t.turnOff : t.turnOn, change({ on: !box.on })),
            button(
              t.remove,
              async () => {
                if (!confirm(t.removeMailbox(box.title))) return;
                await ask('DELETE', `/api/sources/${box.id}`);
                if (lettersOf.source === box.id) lettersOf.source = null;
                if (letter?.source === box.id) letter = null;
                await loadMail();
              },
              'quiet danger',
            ),
          ),
          tick(t.mailReads, box.reads, (on) => change({ reads: on })().catch((error) => say(reason(error)))),
          make('p', { class: 'note' }, t.mailReadsText),
          fold(
            `password-${box.id}`,
            t.changePassword,
            input(password, 'password', t.mailPassword, { type: 'password', autocomplete: 'new-password' }),
            button(t.save, async () => {
              await ask('POST', `/api/mail/${box.id}/password`, password);
              await loadMail();
              say(t.saved);
            }),
          ),
        ]
      : []),
  );
}

function boxSection() {
  const t = TEXT[lang];
  const add = async () => {
    say(t.lookingThere);
    await ask('POST', '/api/mail', newBox);
    say(t.sourceAdded(newBox.address));
    newBox = {};
    await loadMail();
  };
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.mailboxes),
    make('p', null, t.mailText),
    post.mailboxes.length ? make('ul', null, ...post.mailboxes.map(boxRow)) : make('p', null, t.noMailboxes),
    input(newBox, 'address', t.mailAddress, { inputmode: 'email', placeholder: 'ada@example.com' }),
    input(newBox, 'password', t.mailPassword, { type: 'password', autocomplete: 'new-password' }),
    make('p', { class: 'note' }, t.mailPasswordText),
    fold('mail-servers', t.mailServers, input(newBox, 'imap', t.imapServer, { placeholder: 'imap.example.com:993' }), input(newBox, 'smtp', t.smtpServer, { placeholder: 'smtp.example.com:465' }), input(newBox, 'user', t.mailUser)),
    tick(t.mailReads, newBox.reads === true, (on) => (newBox.reads = on)),
    make('p', { class: 'note' }, t.mailReadsText),
    make('div', { class: 'actions' }, button(t.addMailbox, add, '')),
  );
}

function drawMail() {
  const t = TEXT[lang];
  if (!post) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    loadMail().catch((error) => say(reason(error)));
    return;
  }
  const parts = post.mailboxes.length ? [letter ? letterEditor() : null, letterList(), draftSection()] : [];
  main.replaceChildren(...parts.filter(Boolean), boxSection());
}
