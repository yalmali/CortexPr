'use strict';

/** Whether a new chat is one of the agent. */
let agentChosen = true;
/** Settings of the agent and what it did, once somebody looked. */
let agent = null;
let deeds = null;
/** What was opened stays open when the card is drawn again. */
const opened = new Map();

function forgetAgent() {
  agentChosen = true;
  agent = null;
  deeds = null;
  opened.clear();
}

/** Something to unfold; `key` names it over redraws. */
function fold(key, title, ...content) {
  const node = make('details', opened.get(key) ? { open: '' } : null, make('summary', null, title), ...content);
  node.addEventListener('toggle', () => opened.set(key, node.open));
  return node;
}

function button(text, work, kind = 'quiet') {
  return make('button', { type: 'button', class: kind, onclick: action(work) }, text);
}

/** Marks that turn or hide a part of a text would make a command look like
 *  another one. */
function exact(value) {
  const hides = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]/g;
  return String(value).replace(hides, (c) => `\\u{${c.codePointAt(0).toString(16)}}`);
}

/** What an action would do, exactly as it will be done. */
function deed(a) {
  const t = TEXT[lang];
  const { command, path, content, old, new: next } = a.input;
  // The values of all other tools as they are. The tool decides, so that a
  // value with the name of a command cannot hide the rest.
  if (!['look', 'run', 'write_file', 'give_file'].includes(a.tool)) {
    const { reason: _, ...values } = a.input;
    return Object.entries(values).map(([name, value]) => make('p', { class: 'text' }, make('b', null, `${t.inputNames[name] ?? exact(name)}: `), exact(typeof value === 'object' ? JSON.stringify(value, null, 2) : value)));
  }
  if (command !== undefined) return [make('pre', { tabindex: '0' }, exact(command))];
  const parts = [make('code', null, exact(path))];
  if (a.tool !== 'write_file') return parts;
  const text = (title, value) => [make('small', null, title), make('pre', { tabindex: '0' }, exact(value))];
  const change = content !== undefined ? text(t.wholeFile, content) : [...text(t.replaces, old), ...text(t.by, next)];
  // Before a decision nothing is folded away.
  return a.state === 'waiting' ? [...parts, ...change] : [...parts, fold(`t${a.id}`, t.content, ...change)];
}

function decisions(a, changed) {
  const t = TEXT[lang];
  const decide = (what, body) => async () => {
    await ask('POST', `/api/actions/${a.id}/${what}`, body ?? {});
    await changed();
  };
  return make(
    'div',
    { class: 'actions' },
    button(t.allow, decide('allow'), ''),
    button(t.deny, decide('deny'), 'quiet danger'),
    a.outside ? make('p', { class: 'note' }, t.outsideText) : button(t.allowAll, decide('allow', { all: true })),
    a.fetched ? make('p', { class: 'note' }, t.fetchedText) : null,
  );
}

/** Undo, or confirm what would go back by itself. */
function wayBack(a, changed) {
  const t = TEXT[lang];
  if (a.undo === 'done') return make('p', { class: 'note' }, t.undone);
  if (a.undo !== 'yes') return null;
  const undo = button(t.undo, async () => {
    await ask('POST', `/api/actions/${a.id}/undo`);
    say(t.undone);
    await changed();
  });
  if (!a.returnsAt) return make('div', { class: 'actions' }, undo);
  if (a.returnsAt < Date.now()) return make('p', { class: 'note' }, t.wentBack);
  const time = new Date(a.returnsAt).toLocaleTimeString(lang, { timeStyle: 'short' });
  const keep = button(
    t.keep,
    async () => {
      await ask('POST', `/api/actions/${a.id}/keep`);
      await changed();
    },
    '',
  );
  return make('div', null, make('p', null, t.returns(time)), make('div', { class: 'actions' }, keep, undo));
}

/** `output` is what a running command printed until now. */
function actionCard(a, output, changed) {
  const t = TEXT[lang];
  const said = make('div', null, a.output ? make('pre', { tabindex: '0' }, a.output) : null);
  const printed = fold(`o${a.id}`, t.output, said);
  const fetchAll = async () => {
    if (!printed.open || said.dataset.whole) return;
    said.dataset.whole = 'yes';
    const whole = await ask('GET', `/api/actions/${a.id}`);
    said.replaceChildren(make('pre', { tabindex: '0' }, whole.output || t.noOutput));
  };
  const load = () => fetchAll().catch((error) => say(reason(error)));
  printed.addEventListener('toggle', load);
  if (printed.open) load();
  const state = make('small', { class: `state ${a.state}` }, t.actionStates[a.state] ?? a.state);
  const given = a.tool === 'give_file' && a.state === 'done';
  const over = ['done', 'failed', 'stopped'].includes(a.state);
  return make(
    'div',
    { class: `action ${a.state}`, role: 'group', 'aria-label': t.tools[a.tool] ?? a.tool },
    make('div', { class: 'line' }, make('strong', null, t.tools[a.tool] ?? a.tool), state),
    a.admin ? make('small', { class: 'admin' }, t.asAdmin) : null,
    a.input.reason ? make('p', null, t.why(exact(a.input.reason))) : null,
    ...deed(a),
    a.state === 'waiting' ? decisions(a, changed) : null,
    a.state === 'running' && output ? make('pre', { tabindex: '0' }, output) : null,
    given ? button(t.download, () => save(encodeURIComponent(a.input.path)), '') : null,
    over && !given ? printed : null,
    wayBack(a, changed),
  );
}

/** The text of an answer with the actions where they happened. */
function withActions(m, changed) {
  const bytes = new TextEncoder().encode(m.text);
  const parts = [];
  let from = 0;
  for (const a of m.actions) {
    parts.push(...written(new TextDecoder().decode(bytes.slice(from, a.place))), actionCard(a, m.output, changed));
    from = a.place;
  }
  return [...parts, ...written(new TextDecoder().decode(bytes.slice(from)))];
}

function agentChoice() {
  const t = TEXT[lang];
  const box = make('input', { type: 'checkbox', id: 'agent' });
  box.checked = agentChosen;
  box.addEventListener('change', () => (agentChosen = box.checked));
  return make('div', { class: 'choice' }, make('label', { for: 'agent' }, box, t.agentChoice), make('p', { class: 'note' }, t.agentChoiceText));
}

async function loadAgent() {
  agent = await ask('GET', '/api/agent');
  if (deeds) deeds = (await ask('GET', '/api/actions')).actions;
  if (view === 'server') draw();
}

function haltButton() {
  const t = TEXT[lang];
  return agent.halted
    ? button(
        t.resume,
        async () => {
          await ask('POST', '/api/agent/resume');
          await loadAgent();
        },
        '',
      )
    : button(
        t.halt,
        async () => {
          await ask('POST', '/api/agent/halt');
          await loadAgent();
        },
        'quiet danger',
      );
}

/** The part of the server's page about the agent. */
function agentSection() {
  const t = TEXT[lang];
  if (!agent) {
    loadAgent().catch((error) => say(reason(error)));
    return make('section', null, make('h2', null, t.agent), make('p', null, t.loading));
  }
  const choice = make('select', { id: 'ask-when' }, ...Object.entries(t.askWhen).map(([value, text]) => make('option', { value }, text)));
  choice.value = agent.ask;
  choice.addEventListener('change', async () => {
    try {
      await ask('POST', '/api/agent', { ask: choice.value });
      say(t.saved);
    } catch (error) {
      say(reason(error));
    }
    await loadAgent().catch(() => {});
  });
  return make(
    'section',
    null,
    make('div', { class: 'row' }, make('h2', null, t.agent), haltButton()),
    make('p', null, agent.halted ? t.haltedText : t.agentText),
    agent.canAct || agent.admin ? null : make('p', { class: 'wrong' }, t.cannotAct(agent.problem)),
    make('label', { for: 'ask-when' }, t.askWhenLabel),
    choice,
    agent.ask === 'never' ? make('p', { class: 'wrong' }, t.neverText) : null,
    make('h2', { class: 'below' }, t.admin),
    make('p', null, agent.admin ? t.adminOn : t.adminOff),
    copyBox(agent.admin ? agent.adminCommand.replace(/on$/, 'off') : agent.adminCommand),
    make(
      'div',
      { class: 'actions' },
      button(deeds ? t.hideDeeds : t.showDeeds, async () => {
        deeds = deeds ? null : (await ask('GET', '/api/actions')).actions;
        draw();
      }),
    ),
    deeds?.length === 0 ? make('p', null, t.noDeeds) : null,
    ...(deeds ?? []).map((a) => make('div', null, make('small', null, `${when(a.at)}${a.who ? ` · ${t.allowedBy(a.who)}` : ''}`), actionCard(a, '', loadAgent))),
  );
}
