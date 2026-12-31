'use strict';

/** Packs of others, once somebody looked; the one that is looked at before it is added. */
let packs = null;
let newPack = {};
/** The open screen: pack, number, what was typed and what came. */
let openScreen = null;

function forgetPacks() {
  packs = null;
  newPack = {};
  openScreen = null;
}

async function loadPacks() {
  ({ packs } = await ask('GET', '/api/packs'));
}

/** What a pack brings, in plain words, before it is added. */
function packContent({ content, skills, files, careful }) {
  const t = TEXT[lang];
  const p = t.packs;
  const tools = content.tool.map((tool) =>
    make(
      'li',
      null,
      tool.url ? p.far : tool.network ? p.runsOpen : p.runsShut,
      make('code', { class: 'address' }, exact(tool.command || tool.url)),
      tool.secrets.length ? make('p', { class: 'note' }, p.wants(tool.secrets.map(exact).join(', '))) : null,
    ),
  );
  const jobs = content.job.map((job) => make('li', null, p.job(exact(job.title), planText({ plan: job.when })), make('p', { class: 'note lines' }, exact(job.text))));
  const feeds = content.feed.map((feed) => make('li', null, feed.reads ? p.feedReads : p.feed, make('code', { class: 'address' }, exact(feed.address))));
  const taught = skills.map((skill) => make('li', null, p.skill(exact(skill.name)), make('p', { class: 'note' }, exact(skill.about))));
  const screens = content.screen.map((screen) => make('li', null, p.screen(exact(screen.title))));
  return [
    careful ? make('p', { class: 'wrong' }, p.careful) : null,
    make('ul', null, ...tools, ...jobs, ...feeds, ...taught, ...screens),
    make('p', { class: 'note' }, p.files(files.map(exact).join(', '))),
  ];
}

function screenTable({ columns, rows, all }) {
  return [
    make(
      'div',
      { class: 'wide', tabindex: '0' },
      make(
        'table',
        null,
        make('thead', null, make('tr', null, ...columns.map((c) => make('th', { scope: 'col' }, exact(c))))),
        make('tbody', null, ...rows.map((row) => make('tr', null, ...row.map((cell) => make('td', null, exact(cell)))))),
      ),
    ),
    all > rows.length ? make('p', { class: 'note' }, TEXT[lang].packs.first(rows.length, all)) : null,
  ];
}

function screenView(screen) {
  const t = TEXT[lang];
  const { pack, number, typed, came } = openScreen;
  const look = async () => {
    const shown = await ask('POST', `/api/packs/${pack}/screens/${number}`, { input: typed });
    if (openScreen?.pack === pack && openScreen.number === number) openScreen.came = shown;
    draw();
  };
  if (!screen.field.length && !came && !openScreen.asked) {
    openScreen.asked = true;
    look().catch((error) => {
      openScreen = null;
      say(reason(error));
      draw();
    });
  }
  return make(
    'div',
    { class: 'form' },
    make('h3', null, exact(screen.title)),
    ...screen.field.map((field) => input(typed, field.name, exact(field.label))),
    make('div', { class: 'actions' }, button(screen.field.length ? t.packs.show : t.packs.again, look, screen.field.length ? '' : 'quiet')),
    ...(came ? (came.table ? screenTable(came.table) : [make('pre', { tabindex: '0', class: came.failed ? 'wrong' : '' }, exact(came.text))]) : []),
  );
}

function packRow(pack) {
  const t = TEXT[lang];
  const { content } = pack;
  const isOpen = (number) => openScreen?.pack === pack.id && openScreen.number === number;
  const screens = content.screen.map((screen, number) =>
    make(
      'button',
      {
        type: 'button',
        class: isOpen(number) ? '' : 'quiet',
        'aria-expanded': String(isOpen(number)),
        onclick: () => {
          openScreen = isOpen(number) ? null : { pack: pack.id, number, typed: {} };
          draw();
        },
      },
      exact(screen.title),
    ),
  );
  return make(
    'li',
    { class: 'file' },
    make('span', { class: 'name' }, make('span', null, make('strong', null, `${content.name} ${exact(content.version)}`), make('small', null, exact(content.about)))),
    pack.changed ? make('p', { class: 'wrong' }, t.packs.changed) : null,
    screens.length ? make('div', { class: 'actions' }, ...screens) : null,
    ...(openScreen?.pack === pack.id ? [screenView(content.screen[openScreen.number])] : []),
    make(
      'div',
      { class: 'actions' },
      button(t.packs.renew, () => lookAtPack(pack.place)),
      button(
        t.remove,
        async () => {
          if (!confirm(t.packs.remove(content.name))) return;
          await ask('DELETE', `/api/packs/${pack.id}`);
          openScreen = null;
          await loadTools();
        },
        'quiet danger',
      ),
    ),
  );
}

async function lookAtPack(place) {
  say(TEXT[lang].lookingThere);
  newPack = { place, shown: await ask('POST', '/api/packs', { place }) };
  message.textContent = '';
  draw();
}

function packSection() {
  const t = TEXT[lang];
  const { shown } = newPack;
  const add = async () => {
    say(t.lookingThere);
    await ask('POST', '/api/packs', { place: newPack.place, mark: shown.mark });
    newPack = {};
    openScreen = null;
    await loadTools();
    say(t.saved);
  };
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.packs.title),
    make('p', null, t.packs.text),
    packs.length ? make('ul', null, ...packs.map(packRow)) : null,
    ...(shown
      ? [
          make('h3', null, `${shown.content.name} ${exact(shown.content.version)}`),
          make('p', null, exact(shown.content.about)),
          make('p', { class: 'note address' }, exact(newPack.place)),
          ...packContent(shown),
          make(
            'div',
            { class: 'actions' },
            button(shown.replaces ? t.packs.replace : t.packs.add, add, ''),
            button(t.cancel, async () => {
              newPack = {};
              draw();
            }),
          ),
        ]
      : [input(newPack, 'pack', t.packs.place, { spellcheck: 'false' }), make('div', { class: 'actions' }, button(t.packs.look, () => lookAtPack(newPack.pack), '')), make('p', { class: 'note' }, t.packs.own), copyBox('cortex-server pack new my-pack')]),
  );
}
