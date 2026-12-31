'use strict';

const EVERY = 3000;

let machine = null;
/** Lists that are only read when somebody opens them. */
let details = {};
let machineTimer = 0;

function forgetMachine() {
  machine = null;
  details = {};
  desk = null;
  clearTimeout(machineTimer);
}

/** Read again while the page is looked at, and only then. */
async function watch() {
  clearTimeout(machineTimer);
  if (!state || view !== 'machine') return;
  try {
    if (!document.hidden || !machine) {
      machine = await ask('GET', '/api/machine');
      drawNumbers();
    }
  } catch (error) {
    if (!state) return draw();
    say(reason(error));
  }
  if (state && view === 'machine') machineTimer = setTimeout(watch, EVERY);
}

const percent = (value) => new Intl.NumberFormat(lang, { style: 'percent', maximumFractionDigits: 0 }).format(value);

function bar(title, share, text) {
  return make(
    'div',
    { class: 'measure' },
    make('div', { class: 'line' }, make('span', null, title), make('small', null, text)),
    make('meter', { min: 0, max: 1, high: 0.9, optimum: 0, value: share, 'aria-label': title }),
  );
}

function numbers() {
  const t = TEXT[lang];
  const m = machine;
  const of = (used, all) => `${size(used)} / ${size(all)}`;
  return [
    m.attention.length
      ? make(
          'section',
          { class: 'attention' },
          make('h2', null, t.attention),
          make('ul', null, ...m.attention.map((a) => make('li', null, t.attentions[a.code](a.detail)))),
        )
      : make('section', null, make('h2', { class: 'running' }, t.allWell)),
    make(
      'section',
      null,
      make('h2', null, m.name),
      make('p', null, [m.system, t.since(duration(m.upSeconds))].join(' · ')),
      bar(t.processor, m.busy / 100, [percent(m.busy / 100), m.temperature && `${m.temperature.toLocaleString(lang)} °C`].filter(Boolean).join(' · ')),
      bar(t.memory, m.memoryUsed / m.memory, of(m.memoryUsed, m.memory)),
      m.swap ? bar(t.swap, m.swapUsed / m.swap, of(m.swapUsed, m.swap)) : null,
      ...m.disks.map((d) => bar(t.disk(d.folder), 1 - d.free / d.size, t.freeSpace(size(d.free)))),
      make('p', null, t.traffic(size(m.received), size(m.sent))),
    ),
    make(
      'section',
      null,
      make('h2', null, t.processes),
      make(
        'ul',
        { class: 'tight' },
        ...m.processes.map((p) => make('li', null, make('div', null, p.name), make('small', null, `${percent(p.busy / 100)} · ${size(p.memory)}`))),
      ),
    ),
  ];
}

function drawNumbers() {
  document.getElementById('numbers')?.replaceChildren(...numbers());
}

/** A list that opens on wish; read again each time it is opened. */
function more(name, title, path, rows) {
  const t = TEXT[lang];
  const list = make('div', null);
  const fill = () => {
    const found = details[name];
    list.replaceChildren(...(found ? [rows(found)] : []));
  };
  const read = async (query = '') => {
    try {
      details[name] = { ...(await ask('GET', `/api/machine/${path}${query}`)), query };
      fill();
    } catch (error) {
      list.replaceChildren(make('p', null, error.message === 'no_tool' ? t.noTool : reason(error)));
    }
  };
  more.read[name] = read;
  const box = make('details', details[name] ? { open: '' } : null, make('summary', null, title), list);
  box.addEventListener('toggle', () => {
    if (!box.open) delete details[name];
    else if (!details[name]) read();
  });
  fill();
  return make('section', null, box);
}
more.read = {};

const SERVICE_SIGN = { active: '🟢', failed: '🔴' };

function serviceRows({ services }) {
  const t = TEXT[lang];
  const running = services.filter((s) => s.active === 'active').length;
  return make(
    'div',
    null,
    make('p', null, t.serviceCount(services.length, running)),
    make(
      'ul',
      null,
      ...services.map((s) =>
        make(
          'li',
          null,
          make('div', null, `${SERVICE_SIGN[s.active] ?? '⚪'} ${s.name.replace(/\.service$/, '')}`, make('small', null, [s.text, `${s.active} (${s.detail})`].join(' · '))),
          make(
            'button',
            {
              type: 'button',
              class: 'quiet',
              'aria-label': t.logOf(s.name),
              onclick: action(async () => {
                details.log = { lines: [] };
                draw();
                await more.read.log(`?service=${encodeURIComponent(s.name)}&own=${s.own}`);
                document.getElementById('log').scrollIntoView({ behavior: 'smooth' });
              }),
            },
            t.log,
          ),
        ),
      ),
    ),
  );
}

function logRows({ lines, limited, query }) {
  const t = TEXT[lang];
  const service = new URLSearchParams(query).get('service');
  const errors = query?.includes('errors=true');
  const button = (title, value) =>
    make('button', { type: 'button', class: 'quiet', onclick: action(() => more.read.log(value)) }, title);
  return make(
    'div',
    null,
    make('p', null, service ? t.logOf(service) : errors ? t.onlyErrors : t.newestFirst),
    make('div', { class: 'actions' }, service || errors ? button(t.wholeLog, '') : null, errors ? null : button(t.onlyErrors, '?errors=true')),
    limited ? make('p', { class: 'note' }, t.logLimited) : null,
    lines.length
      ? make(
          'ul',
          { class: 'tight' },
          ...lines.map((l) => make('li', l.level <= 3 ? { class: 'error' } : null, make('div', null, l.text, make('small', null, `${when(l.at)} · ${l.from}`)))),
        )
      : make('p', null, t.logEmpty),
  );
}

function portRows({ ports }) {
  const t = TEXT[lang];
  return make(
    'ul',
    { class: 'tight' },
    ...ports.map((p) =>
      make('li', null, make('div', null, `${p.kind} ${p.port}`, make('small', null, p.program || t.unknownProgram)), make('small', null, p.outside ? t.outside : t.onlyHere)),
    ),
  );
}

function updateRows({ packages, manager, restart }) {
  const t = TEXT[lang];
  return make(
    'div',
    null,
    make('p', null, packages.length ? t.updateCount(packages.length, manager) : t.noUpdates(manager)),
    restart ? make('p', null, t.attentions.restart()) : null,
    make('ul', { class: 'tight' }, ...packages.map(([name, version]) => make('li', null, make('div', null, name), make('small', null, version)))),
  );
}

/** The remote desktop, a program of its own; null until it is read. */
let desk = null;
const deskWish = { clipboard: false, sound: false };

async function loadDesk() {
  desk = await ask('GET', '/api/desk');
  const place = document.getElementById('desk');
  if (!place) return;
  place.replaceWith(deskSection());
  if (desk.fetching) setTimeout(() => loadDesk().catch((error) => say(reason(error))), 2000);
}

function deskSection() {
  const t = TEXT[lang];
  const d = t.desk;
  const change = (what) =>
    action(async (button) => {
      button.textContent = d.busy;
      await ask('POST', '/api/desk', { do: what, ...deskWish });
      await loadDesk();
    });
  // It lies beside this page, also when that comes through a tunnel.
  const open = (control) =>
    action(async () => {
      const { token } = await ask('POST', '/api/desk/open', { control });
      const port = Number(location.port) + (Number(location.port) > 64535 ? -1000 : 1000);
      window.open(`http://${location.hostname}:${port}/#token=${token}`, '_blank', 'noopener');
      await loadDesk();
    });
  const button = (text, onclick, kind = '') => make('button', { type: 'button', class: kind, onclick }, text);
  const wish = (name) => tick(d[name], deskWish[name], (on) => (deskWish[name] = on));
  const stop = () => {
    let sure = false;
    const end = change('off');
    return button(d.stop, (event) => {
      if (sure) return end(event);
      sure = true;
      event.currentTarget.before(make('p', { role: 'status' }, d.sure));
    }, 'quiet danger');
  };
  let rows = [];
  if (!desk) rows = [make('p', null, t.loading)];
  else if (!desk.program) rows = [make('p', null, d.missing)];
  else if (!desk.ready) {
    rows = [
      make('p', null, d.fetchText),
      desk.problem ? make('p', { class: 'wrong' }, desk.problem) : null,
      desk.fetching ? make('p', { role: 'status' }, d.busy) : button(d.fetch, change('get')),
    ];
  } else if (!desk.on) rows = [wish('clipboard'), wish('sound'), button(d.start, change('on'))];
  else {
    rows = [
      ...desk.guests.map((g) => make('small', null, g.control ? d.uses(g.name) : d.sees(g.name))),
      desk.guests.some((g) => g.control) ? null : make('p', null, d.size),
      make('div', { class: 'actions' }, button(d.use, open(true)), button(d.look, open(false), 'quiet')),
      stop(),
    ];
  }
  return make('section', { id: 'desk' }, make('h2', null, d.title), make('p', null, d.about), ...rows);
}

function drawMachine() {
  const t = TEXT[lang];
  const log = more('log', t.log, 'log', logRows);
  log.id = 'log';
  main.replaceChildren(
    make('div', { id: 'numbers' }, ...(machine ? numbers() : [make('section', null, make('p', null, t.loading))])),
    deskSection(),
    more('services', t.services, 'services', serviceRows),
    log,
    more('updates', t.updates, 'updates', updateRows),
    more('ports', t.ports, 'ports', portRows),
  );
  clearTimeout(machineTimer);
  machineTimer = setTimeout(watch, machine ? EVERY : 0);
  loadDesk().catch((error) => say(reason(error)));
}
