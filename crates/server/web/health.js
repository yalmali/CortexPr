'use strict';

let body = null;
let measured = null;
let entries = null;
let entriesOf = { search: '', kind: '' };
let openMeasure = null;
let measureWords = '';
let newHealth = {};
let healthTimer = 0;

function forgetHealth() {
  clearTimeout(healthTimer);
  body = null;
  measured = null;
  entries = null;
  entriesOf = { search: '', kind: '' };
  openMeasure = null;
  measureWords = '';
  newHealth = {};
}

async function loadHealth(more = false) {
  clearTimeout(healthTimer);
  const skip = more ? entries.length : 0;
  const fresh = await ask('GET', '/api/medical');
  if (fresh.sources.length) {
    const [one, two] = await Promise.all([ask('GET', '/api/medical/measures'), ask('POST', '/api/medical/records', { ...entriesOf, skip })]);
    measured = one.measures;
    entries = more ? [...entries, ...two.records] : two.records;
    entries.whole = two.records.length < 100;
  }
  body = fresh;
  if (view !== 'health') return;
  draw();
  // A large file takes a while.
  if (body.sources.some((s) => s.state === 'reading')) healthTimer = setTimeout(() => loadHealth().catch((error) => say(reason(error))), 1500);
}

function amount(value) {
  return new Intl.NumberFormat(lang, { maximumFractionDigits: 2 }).format(value);
}

function usual({ low, high }) {
  const t = TEXT[lang];
  if (low !== null && high !== null) return t.usualRange(amount(low), amount(high));
  if (low !== null) return t.usualFrom(amount(low));
  return high !== null ? t.usualTo(amount(high)) : null;
}

function isOut({ value, low, high }) {
  return value !== null && ((low !== null && value < low) || (high !== null && value > high));
}

/** The values over time as a line, with the usual range behind it. */
function curve(points, { title, low, high }) {
  const shape = (name, attributes, text) => {
    const node = document.createElementNS('http://www.w3.org/2000/svg', name);
    for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
    if (text) node.textContent = text;
    return node;
  };
  const values = points.map((p) => p[1]).concat([low, high].filter((v) => v !== null));
  const [least, most] = [Math.min(...values), Math.max(...values)];
  const span = most - least || 1;
  const [first, last] = [points[0][0], points.at(-1)[0]];
  const x = (at) => 10 + (580 * (at - first)) / (last - first || 1);
  const y = (value) => 130 - (120 * (value - least)) / span;
  const svg = shape('svg', { viewBox: '0 0 600 140', class: 'curve', role: 'img' });
  svg.append(shape('title', {}, title));
  if (low !== null || high !== null) {
    const top = y(high ?? most);
    svg.append(shape('rect', { x: 0, y: top, width: 600, height: Math.max(1, y(low ?? least) - top), class: 'usual' }));
  }
  if (points.length > 1) svg.append(shape('polyline', { points: points.map(([at, v]) => `${x(at)},${y(v)}`).join(' ') }));
  if (points.length < 80) for (const [at, v] of points) svg.append(shape('circle', { cx: x(at), cy: y(v), r: 3 }));
  return svg;
}

function measureRow(m) {
  const t = TEXT[lang];
  const open = openMeasure?.title === m.title && openMeasure.unit === m.unit;
  const toggle = action(async () => {
    openMeasure = open ? null : { title: m.title, unit: m.unit, ...(await ask('POST', '/api/medical/series', { title: m.title, unit: m.unit })) };
    draw();
  });
  const about = [when(m.at), usual(m), t.healthCount(m.count)];
  return make(
    'li',
    { class: 'file' },
    make('button', { type: 'button', class: 'name', 'aria-expanded': String(open), onclick: toggle }, make('span', null, `${m.title}: ${amount(m.value)} ${m.unit}`, make('small', null, about.filter(Boolean).join(' · ')))),
    isOut(m) ? make('p', { class: 'wrong' }, t.outOfRange) : null,
    open ? curve(openMeasure.points, m) : null,
    open ? make('p', { class: 'note' }, openMeasure.points.slice(-12).reverse().map(([at, v]) => `${new Date(at).toLocaleDateString(lang)}: ${amount(v)}`).join(' · ')) : null,
  );
}

function measureSection() {
  const t = TEXT[lang];
  const list = make('ul');
  const fill = () => {
    const words = measureWords.trim().toLocaleLowerCase(lang);
    list.replaceChildren(...measured.filter((m) => m.title.toLocaleLowerCase(lang).includes(words)).slice(0, 60).map(measureRow));
  };
  const words = make('input', { type: 'search', placeholder: t.findMeasure, 'aria-label': t.findMeasure, value: measureWords });
  words.addEventListener('input', () => {
    measureWords = words.value;
    fill();
  });
  fill();
  return make('section', null, make('h2', null, t.measures), words, list);
}

function healthEntryRow(r) {
  const t = TEXT[lang];
  const value = r.value === null ? '' : `: ${amount(r.value)} ${r.unit}`;
  const about = [t.healthKinds[r.kind], r.at ? when(r.at) : null, usual(r), r.source];
  const long = r.text.length > 300;
  return make(
    'li',
    { class: 'file' },
    make('span', { class: 'name' }, make('span', null, `${r.title}${value}`, make('small', null, about.filter(Boolean).join(' · ')))),
    r.text ? (long ? fold(`health-${r.id}`, `${r.text.slice(0, 120)}…`, make('p', { class: 'text' }, r.text)) : make('p', { class: 'text' }, r.text)) : null,
  );
}

function entrySection() {
  const t = TEXT[lang];
  const again = () => loadHealth().catch((error) => say(reason(error)));
  const words = make('input', { type: 'search', placeholder: t.searchHealth, 'aria-label': t.searchHealth, value: entriesOf.search });
  const form = make('form', { class: 'find' }, words);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    entriesOf.search = words.value.trim();
    again();
  });
  const kind = make('select', { 'aria-label': t.allKinds }, ...Object.entries({ '': t.allKinds, ...t.healthKinds }).map(([value, text]) => make('option', { value }, text)));
  kind.value = entriesOf.kind;
  kind.addEventListener('change', () => {
    entriesOf.kind = kind.value;
    again();
  });
  return make(
    'section',
    null,
    make('h2', null, t.healthRecords),
    make('div', { class: 'actions' }, kind, form),
    entries.length ? make('ul', null, ...entries.map(healthEntryRow)) : make('p', null, t.noNews),
    entries.length && !entries.whole ? button(t.olderNews, () => loadHealth(true)) : null,
  );
}

function healthRow(s) {
  const t = TEXT[lang];
  const about = [t.healthStates[s.state], s.okAt ? when(s.okAt) : null, t.healthCount(s.count), exact(s.address)];
  return make(
    'li',
    { class: 'file' },
    make('span', { class: 'name' }, make('span', null, exact(s.name), make('small', null, about.filter(Boolean).join(' · ')))),
    s.problem ? make('p', { class: 'wrong' }, t.healthProblems[s.problem] ?? s.problem) : null,
    s.state === 'reading'
      ? null
      : make(
          'div',
          { class: 'actions' },
          button(t.healthAgain, async () => {
            await ask('POST', `/api/medical/sources/${s.id}`);
            await loadHealth();
          }),
          button(
            t.remove,
            async () => {
              if (!confirm(t.removeHealth(s.name))) return;
              await ask('DELETE', `/api/medical/sources/${s.id}`);
              openMeasure = null;
              await loadHealth();
            },
            'quiet danger',
          ),
        ),
  );
}

function healthSourceSection() {
  const t = TEXT[lang];
  const begin = (path) => async () => {
    await ask('POST', path, newHealth);
    newHealth = {};
    say(t.healthReading);
    await loadHealth();
  };
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.health),
    make('p', null, t.healthText),
    tick(t.healthOpen, body.open, async (open) => {
      try {
        await ask('POST', '/api/medical/open', { open });
        body.open = open;
      } catch (error) {
        say(reason(error));
        draw();
      }
    }),
    make('p', { class: 'note' }, t.healthOpenText),
    make('h3', null, t.healthSources),
    body.sources.length ? make('ul', null, ...body.sources.map(healthRow)) : make('p', null, t.noHealth),
    input(newHealth, 'path', t.healthAdd, { placeholder: '/home/ada/export.zip', spellcheck: 'false' }),
    make('p', { class: 'note' }, t.healthAddText),
    make('div', { class: 'actions' }, button(t.healthRead, begin('/api/medical/file'), '')),
    fold(
      'health-server',
      t.healthServer,
      input(newHealth, 'name', t.toolName),
      input(newHealth, 'address', t.sourceAddress, { inputmode: 'url', placeholder: 'https://fhir.example.org/r4' }),
      input(newHealth, 'token', t.healthToken, { type: 'password', autocomplete: 'new-password' }),
      input(newHealth, 'patient', t.healthPatient),
      button(t.connectTool, begin('/api/medical/server')),
    ),
  );
}

function drawHealth() {
  const t = TEXT[lang];
  if (!body) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    loadHealth().catch((error) => say(reason(error)));
    return;
  }
  const full = body.sources.length && measured;
  main.replaceChildren(...(full && measured.length ? [measureSection()] : []), ...(full ? [entrySection()] : []), healthSourceSection());
}
