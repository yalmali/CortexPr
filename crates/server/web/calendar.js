'use strict';

const HOLIDAYS = (code) => `https://calendar.google.com/calendar/ical/${code}.turkish%23holiday%40group.v.calendar.google.com/public/basic.ics`;
const DAY_MS = 86400000;

/** Days are named by their text, 2027-01-03, so that no zone can move them. */
let calendar = null;
let month = '';
let day = '';
let eventForm = null;
let jobs = null;
let jobForm = null;

function forgetCalendar() {
  calendar = null;
  month = '';
  day = '';
  eventForm = null;
  jobs = null;
  jobForm = null;
}

const dayText = (date) => date.toISOString().slice(0, 10);
const dayDate = (text) => new Date(`${text}T00:00:00Z`);
const plusDays = (text, days) => dayText(new Date(dayDate(text).getTime() + days * DAY_MS));
/** Today on the clock of the server. */
const today = (zone) => new Date().toLocaleDateString('sv', { timeZone: zone });
const clockTime = (ms) => new Date(ms).toLocaleTimeString(lang, { timeStyle: 'short', timeZone: calendar?.zone });

/** First day that a month shows: a Monday. */
function firstShown() {
  const first = `${month}-01`;
  return plusDays(first, -((dayDate(first).getUTCDay() + 6) % 7));
}

async function loadCalendar() {
  const list = await ask('GET', '/api/jobs');
  jobs = list.jobs;
  day ||= today(list.zone);
  month ||= day.slice(0, 7);
  const from = dayDate(firstShown()).getTime() - DAY_MS;
  calendar = await ask('POST', '/api/events/between', { from, to: from + 44 * DAY_MS });
  if (view === 'calendar') draw();
}

function reload() {
  loadCalendar().catch((error) => say(reason(error)));
}

const eventsOn = (text) => calendar.events.filter((e) => e.day <= text && text <= e.lastDay);

function monthGrid() {
  const t = TEXT[lang];
  const now = today(calendar.zone);
  const named = (options) => new Intl.DateTimeFormat(lang, { ...options, timeZone: 'UTC' });
  const step = (by) =>
    action(async () => {
      const [year, number] = month.split('-').map(Number);
      month = dayText(new Date(Date.UTC(year, number - 1 + by, 1))).slice(0, 7);
      day = month === now.slice(0, 7) ? now : `${month}-01`;
      await loadCalendar();
    });
  const days = Array.from({ length: 42 }, (_, i) => plusDays(firstShown(), i));
  // The last week can lie completely in the next month.
  const weeks = days[35].slice(0, 7) === month ? 6 : 5;
  const cell = (text) => {
    const events = eventsOn(text);
    const names = events.slice(0, 2).map((e) => make('span', { class: e.source ? 'mark foreign' : 'mark' }, e.title));
    const said = [named({ dateStyle: 'full' }).format(dayDate(text)), events.length ? t.eventCount(events.length) : ''];
    const attributes = {
      type: 'button',
      class: ['day', text.slice(0, 7) === month ? '' : 'other', text === now ? 'now' : ''].join(' ').trim(),
      'aria-label': said.filter(Boolean).join(', '),
      onclick: () => {
        day = text;
        draw();
      },
    };
    if (text === day) attributes['aria-current'] = 'date';
    return make('button', attributes, make('b', null, String(Number(text.slice(8)))), ...names, events.length > 2 ? make('span', { class: 'mark more' }, `+${events.length - 2}`) : null);
  };
  return make(
    'section',
    null,
    make(
      'div',
      { class: 'line' },
      button('‹', step(-1)),
      make('h2', null, named({ month: 'long', year: 'numeric' }).format(dayDate(`${month}-01`))),
      button('›', step(1)),
    ),
    make(
      'div',
      { class: 'month' },
      ...days.slice(0, 7).map((d) => make('small', { 'aria-hidden': 'true' }, named({ weekday: 'short' }).format(dayDate(d)))),
      ...days.slice(0, weeks * 7).map(cell),
    ),
  );
}

function eventRow(e) {
  const t = TEXT[lang];
  const id = e.event;
  const time = e.allDay ? t.wholeDay : `${clockTime(e.start)} – ${clockTime(e.end)}`;
  const about = [time, e.place, e.source ? t.foreignCalendar : null, e.byAgent ? t.byAgent : null, e.repeats ? t.repeating : null];
  const remove = (title, method, path, body) =>
    button(
      title,
      async () => {
        await ask(method, path, body);
        await loadCalendar();
      },
      'quiet danger',
    );
  return make(
    'li',
    { class: 'file' },
    make('strong', null, e.title),
    make('small', null, about.filter(Boolean).join(' · ')),
    e.notes ? make('p', { class: 'text' }, e.notes) : null,
    id
      ? make(
          'div',
          { class: 'actions' },
          button(t.edit, async () => {
            eventForm = await ask('GET', `/api/events/${id}`);
            draw();
          }),
          e.repeats ? remove(t.onlyThisOne, 'POST', `/api/events/${id}/skip`, { time: e.time }) : null,
          remove(e.repeats ? t.allOfThem : t.remove, 'DELETE', `/api/events/${id}`),
        )
      : null,
  );
}

/** A field that writes into `values`. */
function input(values, name, title, attributes = {}) {
  const id = `f-${name}`;
  const node = attributes.type === 'textarea' ? make('textarea', { id, rows: '3' }) : make('input', { id, type: 'text', autocomplete: 'off', ...attributes });
  node.value = values[name] ?? '';
  node.addEventListener('input', () => (values[name] = node.value));
  return make('div', null, make('label', { for: id }, title), node);
}

function choice(values, name, title, options, changed = () => {}) {
  const id = `f-${name}`;
  const node = make('select', { id }, ...Object.entries(options).map(([value, text]) => make('option', { value }, text)));
  node.value = String(values[name] ?? '');
  node.addEventListener('change', () => {
    values[name] = node.value;
    changed();
  });
  return make('div', null, make('label', { for: id }, title), node);
}

function tick(title, checked, changed) {
  const box = make('input', { type: 'checkbox' });
  box.checked = checked;
  box.addEventListener('change', () => changed(box.checked));
  return make('label', { class: 'tick' }, box, title);
}

function eventEditor() {
  const t = TEXT[lang];
  const e = eventForm;
  const whole = !e.starts.includes('T');
  const kind = { type: whole ? 'date' : 'datetime-local', max: whole ? '2200-12-31' : '2200-12-31T23:59' };
  const remind = { '': t.noReminder, 0: t.atStart, 10: t.before(duration(600)), 30: t.before(duration(1800)), 60: t.before(duration(3600)), 1440: t.before(duration(86400)) };
  if (e.remind !== null && !(e.remind in remind)) remind[e.remind] = t.before(duration(e.remind * 60));
  // Seconds would be shown by some browsers.
  if (!whole) [e.starts, e.ends] = [e.starts, e.ends].map((text) => text.slice(0, 16));
  return make(
    'section',
    { class: 'form' },
    make('h2', null, e.id ? t.editEvent : t.newEvent),
    input(e, 'title', t.eventTitle, { maxlength: '200' }),
    tick(t.wholeDay, whole, (on) => {
      const [first, last] = [e.starts, e.ends].map((text) => (text || day).slice(0, 10));
      [e.starts, e.ends] = on ? [first, last] : [`${first}T09:00`, `${last}T10:00`];
      draw();
    }),
    make('div', { class: 'pair' }, input(e, 'starts', t.starts, kind), input(e, 'ends', whole ? t.lastDay : t.ends, kind)),
    make('div', { class: 'pair' }, choice(e, 'repeats', t.repeats, t.repetitions, draw), choice(e, 'remind', t.reminder, remind)),
    e.repeats ? input(e, 'until', t.until, { type: 'date' }) : null,
    input(e, 'place', t.eventPlace),
    input(e, 'notes', t.notes, { type: 'textarea' }),
    make(
      'div',
      { class: 'actions' },
      button(
        t.save,
        async () => {
          const minutes = e.remind === '' || e.remind === null ? null : Number(e.remind);
          await ask('POST', '/api/events', { ...e, remind: minutes, byAgent: false });
          day = e.starts.slice(0, 10);
          month = day.slice(0, 7);
          eventForm = null;
          await loadCalendar();
        },
        '',
      ),
      button(t.cancel, async () => {
        eventForm = null;
        draw();
      }),
    ),
  );
}

function daySection() {
  const t = TEXT[lang];
  const events = eventsOn(day);
  const title = new Intl.DateTimeFormat(lang, { dateStyle: 'full', timeZone: 'UTC' }).format(dayDate(day));
  const add = async () => {
    eventForm = { id: 0, title: '', starts: `${day}T09:00`, ends: `${day}T10:00`, repeats: '', until: '', remind: 30, place: '', notes: '', zone: '', skips: '' };
    draw();
  };
  return make(
    'section',
    null,
    make('div', { class: 'row' }, make('h2', null, title), button(t.newEvent, add, '')),
    events.length ? make('ul', null, ...events.map(eventRow)) : make('p', null, t.noEvents),
  );
}

/** Every day at 09:00, or on Monday and Friday at 09:00. */
function planText({ plan }) {
  const t = TEXT[lang];
  if (plan.at) return t.onceAt(new Date(`${plan.at.slice(0, 16)}Z`).toLocaleString(lang, { dateStyle: 'medium', timeStyle: 'short', timeZone: 'UTC' }));
  if (plan.every) return t.everyTime(duration(plan.every * 60));
  const days = plan.days.length === 7 ? t.everyDay : plan.days.map(weekday).join(', ');
  return `${days}, ${plan.time.slice(0, 5)}`;
}

/** 1 is Monday; so was 1 January 2024. */
const weekday = (number) => new Intl.DateTimeFormat(lang, { weekday: 'short', timeZone: 'UTC' }).format(new Date(Date.UTC(2024, 0, number)));

function runRow(run) {
  const t = TEXT[lang];
  const known = t.runStates[run.state] ?? t.answerErrors[run.state] ?? t.runStates.failed;
  return make(
    'li',
    run.state === 'running' || run.state === 'done' ? null : { class: 'error' },
    make('div', null, when(run.startedAt), make('small', null, known)),
    run.chat ? button(t.open, () => showChat(run.chat)) : null,
  );
}

/** Go to a chat from another page. */
async function showChat(id) {
  view = 'chat';
  await openChat(id);
}

function jobRow(job) {
  const t = TEXT[lang];
  const [last] = job.runs;
  const next = job.on && job.nextAt ? t.nextRun(when(job.nextAt)) : job.proposed ? t.proposed : t.isOff;
  return make(
    'li',
    { class: 'file' },
    make('strong', null, job.title),
    make('small', null, [planText(job), next].join(' · ')),
    make('p', { class: 'text' }, job.text),
    make(
      'div',
      { class: 'actions' },
      button(
        job.on ? t.turnOff : t.turnOn,
        async () => {
          await ask('POST', `/api/jobs/${job.id}/on`, { on: !job.on });
          await loadCalendar();
        },
        job.on ? 'quiet' : '',
      ),
      button(t.runNow, async () => showChat((await ask('POST', `/api/jobs/${job.id}/now`)).chat)),
      button(t.edit, async () => {
        const { plan } = job;
        jobForm = {
          id: job.id,
          title: job.title,
          text: job.text,
          kind: plan.at ? 'at' : plan.every ? 'every' : 'days',
          at: (plan.at ?? `${plusDays(today(calendar.zone), 1)}T09:00`).slice(0, 16),
          every: plan.every ?? 60,
          days: plan.days ?? [1, 2, 3, 4, 5, 6, 7],
          time: (plan.time ?? '09:00').slice(0, 5),
        };
        draw();
      }),
      button(
        t.remove,
        async () => {
          if (!confirm(t.removeJob(job.title))) return;
          await ask('DELETE', `/api/jobs/${job.id}`);
          await loadCalendar();
        },
        'quiet danger',
      ),
    ),
    last ? fold(`runs${job.id}`, t.runs(when(last.startedAt), t.runStates[last.state] ?? t.runStates.failed), make('ul', null, ...job.runs.map(runRow))) : null,
  );
}

function jobEditor() {
  const t = TEXT[lang];
  const j = jobForm;
  const kinds = {
    days: () => [
      make(
        'div',
        { class: 'ticks' },
        ...[1, 2, 3, 4, 5, 6, 7].map((number) =>
          tick(weekday(number), j.days.includes(number), (on) => (j.days = on ? [...j.days, number].sort() : j.days.filter((d) => d !== number))),
        ),
      ),
      input(j, 'time', t.time, { type: 'time' }),
    ],
    at: () => [input(j, 'at', t.time, { type: 'datetime-local' })],
    every: () => [input(j, 'every', t.minutes, { type: 'number', min: '15' })],
  };
  const plan = () => ({ days: { days: j.days, time: j.time }, at: { at: j.at }, every: { every: Number(j.every) } })[j.kind];
  return make(
    'div',
    { class: 'form' },
    input(j, 'title', t.jobTitle, { maxlength: '100' }),
    input(j, 'text', t.jobText, { type: 'textarea' }),
    choice(j, 'kind', t.jobWhen, t.jobKinds, draw),
    ...kinds[j.kind](),
    make(
      'div',
      { class: 'actions' },
      button(
        t.save,
        async () => {
          await ask('POST', '/api/jobs', { id: j.id, title: j.title, text: j.text, plan: plan() });
          jobForm = null;
          await loadCalendar();
        },
        '',
      ),
      button(t.cancel, async () => {
        jobForm = null;
        draw();
      }),
    ),
  );
}

function jobSection() {
  const t = TEXT[lang];
  const add = async () => {
    jobForm = { title: '', text: '', kind: 'days', days: [1, 2, 3, 4, 5, 6, 7], time: '09:00', at: `${plusDays(today(calendar.zone), 1)}T09:00`, every: 60 };
    draw();
  };
  return make(
    'section',
    { id: 'jobs' },
    make('div', { class: 'row' }, make('h2', null, t.jobs), jobForm ? null : button(t.newJob, add, '')),
    make('p', null, t.jobsText),
    jobForm ? jobEditor() : null,
    jobs.length ? make('ul', null, ...jobs.map(jobRow)) : null,
  );
}

function drawCalendar() {
  const t = TEXT[lang];
  if (!calendar || !jobs) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    reload();
    return;
  }
  const hasHolidays = calendar.events.some((e) => e.source);
  main.replaceChildren(
    monthGrid(),
    eventForm ? eventEditor() : daySection(),
    jobSection(),
    make(
      'section',
      null,
      make('h2', null, t.otherCalendars),
      make('p', null, t.otherCalendarsText),
      make(
        'div',
        { class: 'actions' },
        hasHolidays
          ? null
          : button(t.holidays, async () => {
              await ask('POST', '/api/sources', { address: HOLIDAYS(lang), reads: false });
              await loadCalendar();
              say(t.saved);
            }),
        button(t.exportCalendar, async () => saveText('cortex.ics', 'text/calendar', (await ask('GET', '/api/events/ics')).text)),
      ),
    ),
  );
}

/** Give the browser a text to save. */
function saveText(name, type, text) {
  const address = URL.createObjectURL(new Blob([text], { type }));
  const a = make('a', { href: address, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(address);
}
