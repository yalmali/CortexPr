'use strict';

const SOURCE_SIGN = { works: '🟢', new: '⚪', quiet: '🟡', shaky: '🟡', broken: '🔴', off: '⚪', proposed: '⚪' };

let sources = null;
let items = null;
/** Which entries are listed. */
let listed = { source: null, search: '' };
let openItem = null;
let openSource = null;
let newSource = '';

function forgetNews() {
  sources = null;
  items = null;
  listed = { source: null, search: '' };
  openItem = null;
  openSource = null;
  newSource = '';
}

async function loadNews(more = false) {
  const before = more ? items.at(-1)?.id : undefined;
  const [list, found] = await Promise.all([ask('GET', '/api/sources'), ask('POST', '/api/items', { ...listed, before })]);
  sources = list;
  items = more ? [...items, ...found.items] : found.items;
  items.whole = found.items.length < 100;
  if (view === 'news') draw();
}

/** Why a source could not be read. */
function sourceProblem(text) {
  const t = TEXT[lang];
  return t.sourceProblems[text] ?? text;
}

function sourceRow(source) {
  const t = TEXT[lang];
  const open = openSource === source.id;
  const { id, state: how } = source;
  const change = (body) => async () => {
    await ask('POST', `/api/sources/${id}`, body);
    await loadNews();
  };
  const about = [
    t.sourceStates[how],
    source.okAt ? t.lastWorked(when(source.okAt)) : null,
    source.unseen ? t.unseen(source.unseen) : null,
  ];
  const every = make('select', { 'aria-label': t.howOften }, ...[15, 60, 180, 720, 1440].map((m) => make('option', { value: m }, t.everyTime(duration(m * 60)))));
  if (![...every.options].some((o) => Number(o.value) === source.every)) every.append(make('option', { value: source.every }, t.everyTime(duration(source.every * 60))));
  every.value = String(source.every);
  every.addEventListener('change', () => change({ every: Number(every.value) })().catch((error) => say(reason(error))));
  const waits = how === 'proposed';
  return make(
    'li',
    { class: 'file' },
    make(
      'div',
      { class: 'line' },
      make(
        'button',
        {
          type: 'button',
          class: 'name',
          'aria-expanded': String(open),
          onclick: () => {
            openSource = open ? null : id;
            draw();
          },
        },
        make('span', { 'aria-hidden': 'true' }, source.kind === 'calendar' ? '📅' : SOURCE_SIGN[how]),
        make('span', null, source.title, make('small', null, about.filter(Boolean).join(' · '))),
      ),
      waits ? button(t.turnOn, change({ on: true }), '') : null,
    ),
    source.lastRead ? make('p', { class: 'note' }, t.lastRead(source.lastRead.title, when(source.lastRead.at))) : null,
    source.problem ? make('p', { class: 'wrong' }, sourceProblem(source.problem)) : null,
    open || waits ? make('p', { class: 'note address' }, exact(source.address)) : null,
    open
      ? make(
          'div',
          { class: 'actions' },
          source.on ? button(t.checkNow, async () => {
            await ask('POST', `/api/sources/${id}/check`);
            await loadNews();
          }) : null,
          source.kind === 'feed' ? button(t.itsNews, () => list({ source: id, search: '' })) : null,
          button(source.on ? t.turnOff : t.turnOn, change({ on: !source.on })),
          every,
          source.kind === 'feed' ? tick(t.modelReads, source.reads, (on) => change({ reads: on })().catch((error) => say(reason(error)))) : null,
          button(
            t.remove,
            async () => {
              if (!confirm(t.removeSource(source.title))) return;
              await ask('DELETE', `/api/sources/${id}`);
              if (listed.source === id) listed.source = null;
              await loadNews();
            },
            'quiet danger',
          ),
        )
      : null,
  );
}

async function list(what) {
  listed = what;
  openItem = null;
  await loadNews();
}

/** What the model wrote about an entry. */
function noteOf(item) {
  const t = TEXT[lang];
  const { note } = item;
  if (item.noteState === 'waiting') return make('p', { class: 'note' }, t.willRead);
  if (item.noteState === 'failed') return make('p', { class: 'wrong' }, t.noNote);
  if (item.noteState !== 'done') return null;
  return make(
    'div',
    { class: 'thought' },
    make('small', null, t.readBy(item.model, when(item.noteAt))),
    make('p', { class: 'text' }, note.summary),
    note.why ? make('p', null, make('b', null, t.whyLabel), ' ', note.why) : null,
    note.doubt ? make('p', null, make('b', null, t.doubtLabel), ' ', note.doubt) : null,
    make('small', null, t.importance[note.importance] ?? ''),
  );
}

function itemRow(item) {
  const t = TEXT[lang];
  const open = openItem?.id === item.id;
  const toggle = action(async () => {
    openItem = open ? null : await ask('GET', `/api/items/${item.id}`);
    item.seen = true;
    draw();
  });
  const important = item.noteState === 'done' && item.note.importance >= 3;
  return make(
    'li',
    { class: 'file' },
    make(
      'button',
      { type: 'button', class: item.seen ? 'name' : 'name fresh', onclick: toggle, 'aria-expanded': String(open) },
      make('span', null, important ? '❗ ' : '', item.title || t.noTitle, make('small', null, [item.sourceTitle, when(item.publishedAt ?? item.foundAt)].join(' · '))),
    ),
    open || item.noteState === 'done' ? noteOf(item) : null,
    open ? make('p', { class: 'text' }, openItem.text || t.textGone) : null,
    open
      ? make(
          'div',
          { class: 'actions' },
          item.address ? make('a', { href: item.address, target: '_blank', rel: 'noopener noreferrer' }, t.openPage) : null,
          openItem.text && item.noteState !== 'waiting'
            ? button(item.noteState === 'done' ? t.readAgain : t.letRead, async () => {
                await ask('POST', `/api/items/${item.id}/read`);
                await loadNews();
                say(t.willRead);
              })
            : null,
        )
      : null,
  );
}

function newsList() {
  const t = TEXT[lang];
  const from = sources.sources.find((s) => s.id === listed.source);
  const words = make('input', { type: 'search', placeholder: t.searchNews, 'aria-label': t.searchNews, value: listed.search });
  const form = make('form', { class: 'find' }, words);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    list({ ...listed, search: words.value.trim() }).catch((error) => say(reason(error)));
  });
  return make(
    'section',
    null,
    make('h2', null, from ? from.title : t.news),
    make(
      'div',
      { class: 'actions' },
      from ? button(t.allNews, () => list({ source: null, search: '' })) : null,
      button(t.markSeen, async () => {
        await ask('POST', '/api/items/seen', { source: listed.source });
        await loadNews();
      }),
      form,
    ),
    items.length ? make('ul', null, ...items.map(itemRow)) : make('p', null, t.noNews),
    items.length && !items.whole ? button(t.olderNews, () => loadNews(true)) : null,
  );
}

function sourceSection() {
  const t = TEXT[lang];
  const file = make('input', { type: 'file', accept: '.opml,.xml', hidden: '' });
  file.addEventListener('change', async () => {
    try {
      const { added, known } = await ask('POST', '/api/sources/opml', { text: await file.files[0].text(), reads: false });
      await loadNews();
      say(t.imported(added, known));
    } catch (error) {
      say(reason(error));
    }
  });
  const add = async () => {
    say(t.lookingThere);
    const { id } = await ask('POST', '/api/sources', { address: newSource, reads: true });
    newSource = '';
    await loadNews();
    say(t.sourceAdded(sources.sources.find((s) => s.id === id)?.title ?? ''));
  };
  return make(
    'section',
    null,
    make('h2', null, t.connections),
    sources.sources.length ? make('ul', null, ...sources.sources.map(sourceRow)) : make('p', null, t.noSources),
    make('div', { class: 'below' }, ...field('new-source', t.sourceAddress, newSource, { placeholder: 'example.com' }, (value) => (newSource = value))),
    make(
      'div',
      { class: 'actions' },
      button(t.addSource, add, ''),
      file,
      button(t.importList, async () => file.click()),
      button(t.exportList, async () => saveText('cortex.opml', 'text/xml', (await ask('GET', '/api/sources/opml')).text)),
    ),
  );
}

function readingSection() {
  const t = TEXT[lang];
  return make(
    'section',
    null,
    make('h2', null, t.reading),
    make('p', null, state.model || state.newsModel || state.mailModel ? t.readingText : t.readingNoModel),
    input(sources, 'interests', t.interests, { type: 'textarea' }),
    input(sources, 'most', t.mostRead, { type: 'number', min: '0', max: '1000' }),
    make(
      'div',
      { class: 'actions' },
      button(
        t.save,
        async () => {
          await ask('POST', '/api/sources/reading', { interests: sources.interests, most: Number(sources.most) });
          say(t.saved);
        },
        '',
      ),
    ),
  );
}

function drawNews() {
  const t = TEXT[lang];
  if (!sources) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    loadNews().catch((error) => say(reason(error)));
    return;
  }
  const parts = [sourceSection(), readingSection()];
  if (sources.sources.some((s) => s.kind === 'feed')) parts.unshift(newsList());
  main.replaceChildren(...parts);
}
