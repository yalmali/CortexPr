'use strict';

/** Small enough to pass on a slow line before the server gives up waiting. */
const PIECE = 512 * 1024;
const TRIES = 6;
const PICTURE = /\.(png|jpe?g|gif|webp|avif)$/i;

/** What is shown: a folder, results of a search, or the trash. */
let place = { path: '', sort: 'name', turned: false, dots: false };
let shown = null;
/** Path of the entry whose actions are open, and what is shown of it. */
let chosen = null;
let preview = null;
/** Uploads of this page, also while another tab is shown. */
let transfers = [];
/** What the server copies by itself, and whether somebody asks how far it is. */
let copies = [];
let watching = false;

function size(bytes) {
  const units = ['byte', 'kilobyte', 'megabyte', 'gigabyte', 'terabyte'];
  const step = Math.min(units.length - 1, Math.floor(Math.log2(Math.max(1, bytes)) / 10));
  const value = bytes / 1024 ** step;
  const maximumFractionDigits = step && value < 10 ? 1 : 0;
  return new Intl.NumberFormat(lang, { style: 'unit', unit: units[step], maximumFractionDigits }).format(value);
}

function forgetFiles() {
  for (const t of transfers) t.stopped = true;
  Object.assign(place, { path: '', trash: false, wanted: '' });
  shown = null;
  chosen = null;
  preview = null;
  transfers = [];
  copies = [];
}

/** Load the place that `change` leads to; if that fails the old one stays. */
async function go(change = {}) {
  const next = { ...place, from: 0, ...change };
  const query = new URLSearchParams({ sort: next.sort, turned: next.turned, dots: next.dots, from: next.from });
  let found;
  if (next.trash) found = await ask('GET', '/api/files/trash');
  else if (next.wanted) {
    // A path is in its own encoding already and must not get a second one.
    const wanted = encodeURIComponent(next.wanted);
    if (next.inside) {
      const { hits, whole } = await ask('GET', `/api/files/search?path=${next.path}&text=${wanted}`);
      found = { whole, entries: hits.map((hit) => ({ ...hit.entry, line: hit.line, text: hit.text })) };
    } else found = await ask('GET', `/api/files/find?path=${next.path}&name=${wanted}`);
  } else found = await ask('GET', `/api/files?path=${next.path}&${query}`);
  if (next.from && shown?.entries) found.entries = [...shown.entries, ...found.entries];
  place = { ...next, path: found.path ?? next.path };
  shown = found;
  if (!found.entries?.some((e) => e.path === chosen)) {
    chosen = null;
    preview = null;
  }
  draw();
}

const goTo = (path) => action(() => go({ path, wanted: '', trash: false }));

async function save(path) {
  const { ticket } = await ask('POST', '/api/files/download', { path });
  // The browser saves it itself, with its own progress, and can go on later.
  const a = make('a', { href: `/download/${ticket}`, download: '' });
  document.body.append(a);
  a.click();
  a.remove();
}

async function look(entry) {
  if (entry.kind !== 'file') return null;
  if (PICTURE.test(entry.name)) {
    const { ticket } = await ask('POST', '/api/files/download', { path: entry.path });
    return { picture: `/download/${ticket}` };
  }
  return ask('GET', `/api/files/text?path=${entry.path}`);
}

function previewOf(entry) {
  const t = TEXT[lang];
  if (!preview || entry.kind !== 'file') return null;
  if (preview.picture) return make('img', { src: preview.picture, alt: entry.name, class: 'picture' });
  if (preview.text === null) return make('p', null, t.noPreview);
  return make(
    'div',
    null,
    make('pre', { tabindex: '0' }, preview.text),
    preview.whole ? null : make('p', { class: 'note' }, t.onlyBeginning),
  );
}

function change(what, body) {
  return ask('POST', `/api/files/${what}`, body).then(() => go());
}

function actionsOf(entry) {
  const t = TEXT[lang];
  const button = (title, work, kind = 'quiet') =>
    make('button', { type: 'button', class: kind, onclick: action(work) }, title);
  const { path, name } = entry;
  return make(
    'div',
    { class: 'actions' },
    entry.kind === 'file' ? button(t.download, () => save(path), '') : null,
    entry.kind === 'folder' ? button(t.downloadZip, () => save(path), '') : null,
    button(t.rename, async () => {
      const wanted = prompt(t.newName(name), name);
      if (wanted && wanted !== name) await change('rename', { path, name: wanted });
    }),
    button(t.move, async () => {
      const here = decodeURIComponentSafely(place.path);
      const folder = prompt(t.moveTo(name), here);
      if (!folder || folder === here) return;
      const target = { path, name, folder: encodePath(folder) };
      try {
        await change('rename', target);
      } catch (error) {
        // Another disk has to get a copy first.
        if (error.message !== 'other_disk') throw error;
        await copy({ ...target, move: true });
      }
    }),
    button(t.copy, async () => {
      const here = decodeURIComponentSafely(place.path);
      const folder = prompt(t.copyTo(name), here);
      if (!folder) return;
      const wanted = folder === here ? prompt(t.newName(name), t.copyName(name)) : name;
      if (wanted) await copy({ path, name: wanted, folder: encodePath(folder) });
    }),
    button(
      t.toTrash,
      async () => {
        try {
          await change('trash', { path });
          say(t.thrown(name));
        } catch (error) {
          if (error.message !== 'no_trash' || !confirm(t.deleteForGood(name))) throw error;
          await change('delete', { path });
        }
      },
      'quiet danger',
    ),
    make('small', null, [t.rights(entry.mode.toString(8).padStart(3, '0')), entry.target && `→ ${entry.target}`].filter(Boolean).join(' · ')),
  );
}

/** For a person: a name that is no text is shown as it is written. */
function decodeURIComponentSafely(path) {
  try {
    return decodeURIComponent(path);
  } catch {
    return path;
  }
}

const encodePath = (path) => path.trim().split('/').map(encodeURIComponent).join('/');

const KIND_SIGN = { folder: '📁', link: '🔗', other: '⚙' };

function entryRow(entry) {
  const t = TEXT[lang];
  const folder = entry.kind === 'folder' || entry.leadsToFolder;
  const open = chosen === entry.path;
  const choose = action(async () => {
    preview = null;
    chosen = open ? null : entry.path;
    if (chosen) preview = await look(entry).catch(() => ({ text: null }));
    draw();
  });
  const about = [entry.kind === 'file' ? size(entry.size) : null, when(entry.modified)];
  if (place.wanted) about.push(decodeURIComponentSafely(entry.path));
  return make(
    'li',
    { class: 'file' },
    make(
      'div',
      { class: 'line' },
      make(
        'button',
        { type: 'button', class: 'name', onclick: folder ? goTo(entry.path) : choose },
        make('span', { 'aria-hidden': 'true' }, KIND_SIGN[entry.kind] ?? '📄'),
        make('span', null, entry.name, make('small', null, about.filter(Boolean).join(' · '))),
      ),
      make(
        'button',
        { type: 'button', class: 'quiet', onclick: choose, 'aria-expanded': String(open), 'aria-label': t.actionsOf(entry.name) },
        '⋯',
      ),
    ),
    entry.line ? make('p', { class: 'text' }, make('b', null, t.lineNumber(entry.line)), ' ', entry.text) : null,
    open ? actionsOf(entry) : null,
    open ? previewOf(entry) : null,
  );
}

function thrownRow(thing) {
  const t = TEXT[lang];
  const button = (title, kind, work) =>
    make('button', { type: 'button', class: kind, onclick: action(work) }, title);
  const name = thing.from || decodeURIComponentSafely(thing.path);
  return make(
    'li',
    null,
    make('div', null, name, make('small', null, [thing.deleted.replace('T', ' '), thing.folder ? null : size(thing.size)].filter(Boolean).join(' · '))),
    make(
      'div',
      { class: 'actions' },
      button(t.restore, 'quiet', () => change('trash/restore', { path: thing.path })),
      button(t.deleteNow, 'quiet danger', async () => {
        if (confirm(t.deleteForGood(name))) await change('trash/delete', { path: thing.path });
      }),
    ),
  );
}

/** Send one file in pieces. After a break it goes on where the server is. */
async function send(transfer) {
  const { file, folder } = transfer;
  const begin = (replace) => ask('POST', '/api/files/upload', { folder, name: file.name, size: file.size, replace });
  let up;
  try {
    up = await begin(false);
  } catch (error) {
    if (error.message !== 'exists' || !confirm(TEXT[lang].replace(file.name))) throw error;
    up = await begin(true);
  }
  return pieces(transfer, file, up, 0);
}

/** The content of a file whose upload has begun. `before` is what already went of its folder. */
async function pieces(transfer, file, up, before) {
  let failed = 0;
  while (!up.done) {
    if (transfer.stopped) {
      await ask('DELETE', `/api/files/upload/${up.id}`);
      return false;
    }
    try {
      const piece = file.slice(up.have, up.have + PIECE);
      up = await ask('PUT', `/api/files/upload/${up.id}?from=${up.have}`, piece);
      failed = 0;
    } catch (error) {
      // Only a lost connection is worth another try.
      if (!(error instanceof TypeError) || ++failed === TRIES) throw error;
      await new Promise((done) => setTimeout(done, 500 * 2 ** failed));
    }
    transfer.have = before + up.have;
    drawTransfers();
  }
  return true;
}

/** Everything in a folder of the server, by its name. */
async function thingsIn(path) {
  const all = new Map();
  for (;;) {
    const list = await ask('GET', `/api/files?path=${path}&dots=true&from=${all.size}`);
    for (const entry of list.entries) all.set(entry.name, entry);
    if (!list.entries.length || all.size >= list.total) return all;
  }
}

/**
 * Send files with their paths below a chosen folder. What is there already stays, so that the same
 * folder sent again only sends what is missing.
 */
async function sendFolder(transfer) {
  const sum = { files: 0, same: 0, other: [], failed: [] };
  // Path below the chosen place: where it is on the server, and what was in it before.
  const folders = new Map([['', { path: transfer.folder, there: await thingsIn(transfer.folder) }]]);
  const open = async (path) => {
    if (folders.has(path)) return folders.get(path);
    const cut = path.lastIndexOf('/');
    const above = await open(path.slice(0, Math.max(cut, 0)));
    const name = path.slice(cut + 1);
    const old = above.there.get(name);
    let folder;
    if (old && old.kind !== 'folder') throw new Error('exists');
    if (old) folder = { path: old.path, there: await thingsIn(old.path) };
    else folder = { path: (await ask('POST', '/api/files/folder', { folder: above.path, name })).path, there: new Map() };
    folders.set(path, folder);
    return folder;
  };
  let before = 0;
  for (const { file, path } of transfer.files) {
    if (transfer.stopped) return false;
    try {
      const folder = await open(path.slice(0, path.lastIndexOf('/')));
      const old = folder.there.get(file.name);
      if (old?.kind === 'file' && old.size === file.size) sum.same += 1;
      else if (old) sum.other.push(path);
      else {
        const up = await ask('POST', '/api/files/upload', { folder: folder.path, name: file.name, size: file.size, replace: false });
        if (!(await pieces(transfer, file, up, before))) return false;
        sum.files += 1;
      }
    } catch (error) {
      if (error instanceof TypeError) throw error;
      sum.failed.push(`${path} (${reason(error)})`);
    }
    before += file.size;
    transfer.have = before;
    drawTransfers();
  }
  transfer.why = TEXT[lang].folderSum(sum);
  return true;
}

/** The files of a dropped folder, with their paths. */
async function filesOf(entry, above = '') {
  const path = `${above}${entry.name}`;
  if (entry.isFile) return [{ path, file: await new Promise((done, failed) => entry.file(done, failed)) }];
  const reader = entry.createReader();
  const found = [];
  for (;;) {
    // The browser gives them in portions, and an empty one at the end.
    const some = await new Promise((done, failed) => reader.readEntries(done, failed));
    if (!some.length) return found;
    for (const inner of some) found.push(...(await filesOf(inner, `${path}/`)));
  }
}

const uploadFolder = (files) =>
  startAll([{ file: { name: files[0].path.split('/')[0], size: files.reduce((all, { file }) => all + file.size, 0) }, files, folder: place.path, have: 0 }]);

async function dropped(items) {
  // The list is empty after the first wait.
  const entries = [...items].map((item) => item.webkitGetAsEntry()).filter(Boolean);
  const plain = [];
  for (const entry of entries) {
    const files = await filesOf(entry);
    if (entry.isFile) plain.push(files[0].file);
    else if (files.length) uploadFolder(files);
  }
  if (plain.length) await upload(plain);
}

const upload = (files) => startAll([...files].map((file) => ({ file, folder: place.path, have: 0 })));

async function startAll(added) {
  if (!added.length) return;
  const { folder } = added[0];
  transfers.push(...added);
  drawTransfers();
  // One after the other: together they would only share the same line.
  for (const transfer of added) {
    try {
      transfer.end = (await (transfer.files ? sendFolder : send)(transfer)) ? 'done' : 'stopped';
    } catch (error) {
      transfer.end = 'failed';
      transfer.why = reason(error);
    }
    drawTransfers();
  }
  if (state && !place.trash && place.path === folder && view === 'files') await go();
}

async function copy(input) {
  await ask('POST', '/api/files/copy', input);
  watchCopies();
}

/** Ask how far the copies are, as long as one runs. */
async function watchCopies() {
  if (watching) return;
  watching = true;
  let before = 0;
  try {
    for (;;) {
      ({ copies } = await ask('GET', '/api/files/copies'));
      drawTransfers();
      const runs = copies.filter((c) => c.state === 'running').length;
      if (runs < before && view === 'files' && !place.trash && !place.wanted) await go();
      before = runs;
      if (!runs) return;
      await new Promise((done) => setTimeout(done, 700));
    }
  } catch (error) {
    say(reason(error));
  } finally {
    watching = false;
  }
}

function copyRow(c) {
  const t = TEXT[lang];
  const runs = c.state === 'running';
  const end = t.copyEnd[c.state] ?? t.fileErrors[c.state] ?? c.state;
  const text = `${c.moves ? t.move : t.copy}: ${runs ? `${size(c.have)} / ${size(c.size)}` : end}`;
  const stop = action(async () => {
    await ask('DELETE', `/api/files/copies/${c.id}`);
    copies = copies.filter((other) => runs || other !== c);
    drawTransfers();
  });
  return make(
    'li',
    null,
    make('div', { class: 'grow' }, c.name, make('small', null, text), runs ? make('progress', { max: c.size || 1, value: c.have, 'aria-label': c.name }) : null),
    make('button', { type: 'button', class: 'quiet', onclick: stop }, runs ? t.cancel : t.close),
  );
}

function transferRow(transfer) {
  const t = TEXT[lang];
  const { file, have, end } = transfer;
  const text = end ? [t.transferEnd[end], transfer.why].filter(Boolean).join(': ') : `${size(have)} / ${size(file.size)}`;
  return make(
    'li',
    null,
    make('div', { class: 'grow' }, file.name, make('small', null, text), end ? null : make('progress', { max: file.size, value: have, 'aria-label': file.name })),
    make(
      'button',
      {
        type: 'button',
        class: 'quiet',
        onclick: () => {
          if (end) transfers = transfers.filter((other) => other !== transfer);
          else transfer.stopped = true;
          drawTransfers();
        },
      },
      end ? t.close : t.cancel,
    ),
  );
}

function drawTransfers() {
  document.getElementById('transfers')?.replaceChildren(...copies.map(copyRow), ...transfers.map(transferRow));
}

function pathLine() {
  const parts = place.path.split('/').filter(Boolean);
  const steps = parts.map((part, i) => [decodeURIComponentSafely(part), `/${parts.slice(0, i + 1).join('/')}`]);
  return make(
    'nav',
    { class: 'path', 'aria-label': TEXT[lang].path },
    ...[['/', '/'], ...steps].map(([name, path], i) =>
      make(
        'button',
        { type: 'button', class: 'quiet', onclick: goTo(path), ...(i === steps.length && { 'aria-current': 'page' }) },
        name,
      ),
    ),
  );
}

function toolbar() {
  const t = TEXT[lang];
  const input = make('input', { type: 'file', multiple: '', hidden: '' });
  input.addEventListener('change', () => upload(input.files));
  const whole = make('input', { type: 'file', webkitdirectory: '', hidden: '' });
  whole.addEventListener('change', () => {
    if (whole.files.length) uploadFolder([...whole.files].map((file) => ({ file, path: file.webkitRelativePath })));
    else say(t.folderEmpty);
  });
  const sort = make(
    'select',
    { 'aria-label': t.sort },
    ...Object.entries(t.sorts).map(([value, title]) => make('option', { value }, title)),
  );
  sort.value = `${place.sort}${place.turned ? '-' : ''}`;
  sort.addEventListener('change', () => {
    const turned = sort.value.endsWith('-');
    go({ sort: sort.value.replace('-', ''), turned }).catch((error) => say(reason(error)));
  });
  const wanted = make('input', { type: 'search', placeholder: t.findHere, 'aria-label': t.findHere, value: place.wanted ?? '' });
  const inside = make('select', { 'aria-label': t.searchWhere }, make('option', { value: '' }, t.inNames), make('option', { value: 'yes' }, t.inContents));
  inside.value = place.inside ? 'yes' : '';
  const find = make('form', { class: 'find line' }, wanted, inside, make('button', { type: 'submit', class: 'quiet' }, t.findIt));
  find.addEventListener('submit', (event) => {
    event.preventDefault();
    say(t.searching);
    go({ wanted: wanted.value.trim(), inside: inside.value === 'yes' })
      .then(() => say(''))
      .catch((error) => say(reason(error)));
  });
  const button = (title, work, kind = 'quiet') => make('button', { type: 'button', class: kind, onclick: action(work) }, title);
  return make(
    'div',
    { class: 'actions' },
    make('button', { type: 'button', onclick: () => input.click() }, t.upload),
    input,
    button(t.uploadFolder, () => whole.click()),
    whole,
    button(t.newFolder, async () => {
      const name = prompt(t.folderName);
      if (name) await change('folder', { folder: place.path, name });
    }),
    button(t.trash, () => go({ trash: true })),
    sort,
    find,
  );
}

function drawFiles() {
  const t = TEXT[lang];
  if (!shown) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    go().catch((error) => {
      shown ??= { entries: [], total: 0 };
      draw();
      say(reason(error));
    });
    return;
  }
  const list = place.trash ? shown.things : shown.entries;
  const more = place.trash || place.wanted ? 0 : shown.total - list.length;
  const section = make(
    'section',
    null,
    place.trash
      ? make('div', { class: 'row' }, make('h2', null, t.trash), make('button', { type: 'button', class: 'quiet', onclick: goTo(place.path) }, t.back))
      : pathLine(),
    place.trash ? make('p', null, t.trashText) : toolbar(),
    place.wanted ? make('p', null, t.found(list.length, shown.whole)) : null,
    list.length
      ? make('ul', null, ...list.map(place.trash ? thrownRow : entryRow))
      : make('p', null, place.trash ? t.trashEmpty : place.wanted ? (place.inside ? t.nothingInside : t.nothingFound) : t.folderEmpty),
    more > 0
      ? make('button', { type: 'button', class: 'quiet', onclick: action(() => go({ from: list.length })) }, t.moreFiles(more))
      : null,
    shown.hidden || (place.dots && !place.trash && !place.wanted)
      ? make('button', { type: 'button', class: 'quiet', onclick: action(() => go({ dots: !place.dots })) }, place.dots ? t.hideDots : t.showDots(shown.hidden))
      : null,
    shown.free !== undefined ? make('p', { class: 'note' }, t.freeSpace(size(shown.free))) : null,
  );
  if (!place.trash) {
    section.addEventListener('dragover', (event) => event.preventDefault());
    section.addEventListener('drop', (event) => {
      event.preventDefault();
      dropped(event.dataTransfer.items).catch((error) => say(reason(error)));
    });
  }
  main.replaceChildren(make('ul', { id: 'transfers' }), section);
  drawTransfers();
}
