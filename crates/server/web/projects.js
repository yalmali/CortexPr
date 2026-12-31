'use strict';

const PROJECTS_EVERY = 8000;
/** Name of the agent of the server, as the server writes it. */
const SERVER_AGENT = 'Server agent';

let shared = null;
/** The open project, with everything in it. */
let openProject = null;
let people = null;
let projectTimer = 0;
/** What was typed and not sent yet. */
let typed = {};
let invited = null;
let rulesForm = null;
/** Text of the changes that were opened, by their number. */
let changeTexts = {};

function forgetProjects() {
  shared = null;
  openProject = null;
  people = null;
  typed = {};
  invited = null;
  rulesForm = null;
  changeTexts = {};
  clearTimeout(projectTimer);
}

const isOwner = () => !state.person;

/** Who did something, for the one who looks. */
function whoIs(name) {
  const t = TEXT[lang];
  if (name === SERVER_AGENT) return t.serverAgent;
  if (name === (state.person ?? '')) return t.you;
  return name || t.theOwner;
}

async function loadProjects(id = openProject?.project.id) {
  const list = await ask('GET', '/api/projects');
  const wanted = list.projects.find((p) => p.id === id) ?? list.projects[0];
  const [whole, all] = await Promise.all([wanted && ask('GET', `/api/projects/${wanted.id}`), isOwner() ? ask('GET', '/api/people') : { people: [] }]);
  const isNew = JSON.stringify([shared, openProject, people]) !== JSON.stringify([list, whole ?? null, all.people]);
  shared = list;
  openProject = whole ?? null;
  people = all.people;
  return isNew;
}

/** Others work here at the same time. What is being typed is left alone. */
function watchProjects() {
  clearTimeout(projectTimer);
  projectTimer = setTimeout(async () => {
    if (!state || view !== 'projects') return;
    try {
      const isNew = document.hidden ? false : await loadProjects();
      const types = main.contains(document.activeElement) && /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName);
      if (isNew && !types && view === 'projects') return draw();
    } catch {
      if (!state) return draw();
    }
    if (view === 'projects') watchProjects();
  }, openProject?.changes.some((c) => ['queued', 'running'].includes(c.state)) ? 1000 : PROJECTS_EVERY);
}

const toProject = (method, path, body) => ask(method, `/api/projects/${openProject.project.id}${path}`, body ?? (method === 'GET' ? undefined : {}));

/** A button that changes something in the project and shows it. */
function step(text, method, path, body, kind) {
  return button(
    text,
    async () => {
      await toProject(method, path, body);
      await loadProjects();
      draw();
    },
    kind,
  );
}

function changeState(c) {
  const t = TEXT[lang];
  const undoing = c.undoneBy && openProject.changes.find((u) => u.id === c.undoneBy);
  if (undoing && undoing.state !== 'landed') return t.isUndone;
  if (c.state === 'landed') return c.undoneBy ? t.wasUndone : c.checked ? t.cameInChecked : t.cameIn;
  if (c.state === 'waiting') return c.checked ? t.checkPassed : t.notChecked;
  if (c.state === 'failed') return t.changeFailed[c.why] ?? t.changeFailed.server_failed;
  if (c.state === 'refused') return [t.wasRefused(whoIs(c.acceptedBy)), c.why].filter(Boolean).join(': ');
  return t.changeStates[c.state] ?? c.state;
}

/** Lines that came and went, told by a sign, too, not only by the color. */
function changedLines(text) {
  const lines = exact(text).trimEnd().split('\n');
  return make(
    'pre',
    { class: 'changed', tabindex: '0' },
    ...lines.map((line) => {
      const kind = /^(\+\+\+|---|diff |index )/.test(line) ? 'about' : { '+': 'came', '-': 'went', '@': 'about' }[line[0]];
      return make('span', kind ? { class: kind } : null, `${line}\n`);
    }),
  );
}

function changeRow(c) {
  const t = TEXT[lang];
  const key = `change${c.id}`;
  const text = changeTexts[c.id];
  const failed = ['failed', 'conflict', 'refused'].includes(c.state);
  const files = c.files.map((f) => f.path).join(', ');
  const content = fold(
    key,
    t.whatChanged(c.files.length),
    text ? changedLines(text.diff) : make('p', null, t.loading),
    text && !text.whole ? make('p', null, t.changeCut) : null,
  );
  const loadText = () => {
    if (!content.open || changeTexts[c.id]) return;
    toProject('GET', `/changes/${c.id}`)
      .then((found) => {
        changeTexts[c.id] = { diff: found.diff ?? '', whole: found.whole !== false };
        if (view === 'projects') draw();
      })
      .catch((error) => say(reason(error)));
  };
  content.addEventListener('toggle', loadText);
  const answer = (accept) => async () => {
    const why = accept ? '' : prompt(t.whyRefused);
    if (why === null) return;
    await toProject('POST', `/changes/${c.id}/answer`, { accept, why });
    await loadProjects();
    draw();
  };
  const buttons = [
    c.mayAccept ? button(t.accept, answer(true), '') : null,
    c.mayAccept ? button(t.refuse, answer(false)) : null,
    c.mayWithdraw && !c.mayAccept ? step(t.takeBack, 'DELETE', `/changes/${c.id}`) : null,
    c.state === 'landed' && !c.undoneBy && !c.isFirst && openProject.role !== 'viewer'
      ? button(t.undoChange, async () => {
          if (!confirm(t.undoChangeSure(c.title))) return;
          await toProject('POST', `/changes/${c.id}/undo`);
          await loadProjects();
          draw();
        })
      : null,
  ].filter(Boolean);
  return make(
    'li',
    { class: 'file' },
    make('strong', null, c.undoes ? t.undoOf(c.title) : c.title),
    make('small', null, [whoIs(c.who), when(c.endedAt ?? c.at)].join(' · ')),
    make('p', failed ? { class: 'text wrong' } : { class: 'text' }, c.state === 'conflict' ? t.collided(files) : changeState(c)),
    c.output && failed ? fold(`output${c.id}`, t.checkOutput, make('pre', { tabindex: '0' }, exact(c.output))) : null,
    c.files.length ? content : null,
    buttons.length ? make('div', { class: 'actions' }, ...buttons) : null,
  );
}

function decisionRow(d) {
  const t = TEXT[lang];
  const decide = (text, answer, kind) => step(text, 'POST', `/decisions/${d.id}`, { state: answer }, kind);
  return make(
    'li',
    { class: 'file' },
    make('strong', null, d.title),
    make('small', null, t.proposedBy(whoIs(d.who))),
    d.text ? make('p', { class: 'text' }, d.text) : null,
    d.mayAccept && d.state === 'proposed' ? make('div', { class: 'actions' }, decide(t.accept, 'accepted', ''), decide(t.refuse, 'refused')) : null,
    d.state === 'accepted' && isOwner() ? make('div', { class: 'actions' }, decide(t.noLonger, 'over')) : null,
  );
}

/** One line that is typed, and a button that sends it. */
function sender(name, title, text, send) {
  const go = button(text, async () => {
    const value = (typed[name] ?? '').trim();
    if (!value) return;
    await send(value);
    typed[name] = '';
    await loadProjects();
    draw();
  });
  const form = make('form', { class: 'form' }, input(typed, name, title), go);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    go.click();
  });
  return form;
}

function needsYou() {
  const t = TEXT[lang];
  const changes = openProject.changes.filter((c) => c.mayAccept);
  const decisions = openProject.decisions.filter((d) => d.mayAccept && d.state === 'proposed');
  if (!changes.length && !decisions.length) return null;
  return make('section', { class: 'needs' }, make('h2', null, t.needsYou), make('ul', null, ...changes.map(changeRow), ...decisions.map(decisionRow)));
}

function workRow(w) {
  const t = TEXT[lang];
  const mine = w.who === (state.person ?? '');
  const path = `/works/${w.id}`;
  const may = openProject.role !== 'viewer';
  const buttons = [
    may && w.state === 'open' ? step(t.takeWork, 'POST', path, { state: 'doing' }) : null,
    may && w.state === 'doing' && (mine || isOwner()) ? step(t.workDone, 'POST', path, { state: 'done' }) : null,
    may && w.state === 'doing' && (mine || isOwner()) ? step(t.giveBack, 'POST', path, { state: 'open' }) : null,
    may && w.state === 'open' ? step(t.remove, 'POST', path, { state: 'dropped' }, 'quiet danger') : null,
  ].filter(Boolean);
  return make(
    'li',
    { class: 'file' },
    make('strong', null, w.title),
    make('small', null, [w.state === 'doing' ? t.isAtIt(whoIs(w.who)) : t.nobodyYet, w.paths.join(', ')].filter(Boolean).join(' · ')),
    w.doneWhen ? make('p', { class: 'text' }, t.doneWhen(w.doneWhen)) : null,
    w.note ? make('p', { class: 'text' }, w.note) : null,
    buttons.length ? make('div', { class: 'actions' }, ...buttons) : null,
  );
}

function workSection() {
  const t = TEXT[lang];
  const works = ['doing', 'open'].flatMap((s) => openProject.works.filter((w) => w.state === s));
  return make(
    'section',
    null,
    make('h2', null, t.works),
    works.length ? make('ul', null, ...works.map(workRow)) : make('p', null, t.noWorks),
    openProject.role === 'viewer' ? null : sender('work', t.newWork, t.addWork, (title) => toProject('POST', '/works', { title })),
  );
}

function changeSection() {
  const t = TEXT[lang];
  const open = openProject.changes.filter((c) => !c.mayAccept && ['queued', 'running', 'waiting'].includes(c.state));
  const ended = openProject.changes.filter((c) => !['queued', 'running', 'waiting'].includes(c.state));
  return make(
    'section',
    null,
    make('h2', null, t.changes),
    open.length ? make('ul', null, ...open.map(changeRow)) : null,
    ended.length ? make('ul', null, ...ended.slice(0, 8).map(changeRow)) : make('p', null, t.noChanges),
    ended.length > 8 ? fold('older', t.older, make('ul', null, ...ended.slice(8).map(changeRow))) : null,
  );
}

function decisionSection() {
  const t = TEXT[lang];
  const hold = openProject.decisions.filter((d) => d.state === 'accepted');
  const wait = openProject.decisions.filter((d) => d.state === 'proposed' && !d.mayAccept);
  return make(
    'section',
    null,
    make('h2', null, t.decided),
    make('p', null, t.decidedText),
    hold.length ? make('ul', null, ...hold.map(decisionRow)) : null,
    wait.length ? fold('proposed', t.stillProposed(wait.length), make('ul', null, ...wait.map(decisionRow))) : null,
    openProject.role === 'viewer' ? null : sender('decision', t.newDecision, t.propose, (title) => toProject('POST', '/decisions', { title })),
  );
}

function talkSection() {
  const t = TEXT[lang];
  const line = (m) => make('li', { class: 'file' }, make('small', null, [whoIs(m.who), when(m.at)].join(' · ')), make('p', { class: 'text' }, m.text));
  return make(
    'section',
    null,
    make('h2', null, t.talk),
    openProject.talk.length ? make('ul', null, ...openProject.talk.slice(-20).map(line)) : null,
    sender('talk', t.yourMessage, t.sayIt, (text) => toProject('POST', '/talk', { text })),
  );
}

function peopleSection() {
  const t = TEXT[lang];
  const roles = { member: t.roles.member, viewer: t.roles.viewer, none: t.roles.none };
  const row = (p) => {
    const seat = p.seats.find((s) => s.project === openProject.project.id);
    const values = { [`role${p.id}`]: seat?.role ?? 'none' };
    const set = async () => {
      try {
        await toProject('POST', '/seats', { person: p.id, role: values[`role${p.id}`] });
        await loadProjects();
        document.activeElement?.blur();
        draw();
      } catch (error) {
        say(reason(error));
      }
    };
    return make(
      'li',
      { class: 'file' },
      make('strong', null, p.name),
      make('small', null, p.devices ? (p.lastSeen ? t.lastSeen(when(p.lastSeen)) : '') : t.notJoined),
      choice(values, `role${p.id}`, t.roleIn, roles, set),
      make(
        'div',
        { class: 'actions' },
        button(t.newCode, async () => {
          invited = { name: p.name, code: (await ask('POST', `/api/people/${p.id}/code`, {})).code };
          draw();
        }),
        button(
          t.removePerson,
          async () => {
            if (!confirm(t.removePersonSure(p.name))) return;
            await ask('DELETE', `/api/people/${p.id}`);
            await loadProjects();
            draw();
          },
          'quiet danger',
        ),
      ),
    );
  };
  return make(
    'section',
    null,
    make('h2', null, t.people),
    make('p', null, t.peopleText),
    invited ? make('div', null, make('p', null, t.inviteText(invited.name)), copyBox(`cortex server connect ${invited.code}`)) : null,
    people.length ? make('ul', null, ...people.map(row)) : null,
    sender('person', t.personName, t.invite, async (name) => {
      invited = { name, code: (await ask('POST', '/api/people', { name, project: openProject.project.id, role: 'member' })).code };
    }),
  );
}

function rulesSection() {
  const t = TEXT[lang];
  const { rule, check, name } = openProject.project;
  rulesForm ??= { rule, script: check.script, minutes: String(check.minutes), network: check.network, reads: check.reads.join('\n') };
  const f = rulesForm;
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.rules),
    choice(f, 'rule', t.whoAccepts, t.ruleNames),
    input(f, 'script', t.checkCommand, { type: 'textarea', placeholder: 'npm test' }),
    make('p', null, t.checkText),
    fold(
      'checkMore',
      t.checkMore,
      input(f, 'minutes', t.checkMinutes, { type: 'number', min: '1' }),
      tick(t.checkNetwork, f.network, (on) => (f.network = on)),
      input(f, 'reads', t.checkReads, { type: 'textarea' }),
    ),
    make(
      'div',
      { class: 'actions' },
      button(
        t.save,
        async () => {
          const reads = f.reads.split('\n').map((l) => l.trim()).filter(Boolean);
          const done = await toProject('POST', '/rules', { rule: f.rule, check: { script: f.script, minutes: Number(f.minutes) || 10, network: f.network, reads } });
          rulesForm = null;
          await loadProjects();
          draw();
          say(done.problem ? t.noShelter : t.saved);
        },
        '',
      ),
      button(
        t.deleteProject,
        async () => {
          const typedName = prompt(t.deleteProjectSure(name));
          if (typedName === null) return;
          await toProject('DELETE', '', { name: typedName });
          openProject = null;
          rulesForm = null;
          await loadProjects();
          draw();
        },
        'quiet danger',
      ),
    ),
  );
}

function headSection() {
  const t = TEXT[lang];
  const values = { project: String(openProject.project.id) };
  const go = () => {
    [typed, invited, rulesForm, changeTexts] = [{}, null, null, {}];
    loadProjects(Number(values.project))
      .then(() => {
        document.activeElement?.blur();
        draw();
      })
      .catch((error) => say(reason(error)));
  };
  const name = openProject.project.name;
  const here = [t.theOwner, ...openProject.seats.map((s) => (s.role === 'viewer' ? t.looksOn(s.name) : s.name))];
  return make(
    'section',
    null,
    make('h2', null, name),
    shared.projects.length > 1 ? choice(values, 'project', t.otherProject, Object.fromEntries(shared.projects.map((p) => [p.id, p.name])), go) : null,
    make('p', null, t.whoIsHere(here.join(', '))),
    openProject.role === 'viewer' ? null : fold('howto', t.howToWork, make('p', null, t.howToGet), copyBox(`cortex server project get "${name}"`), make('p', null, t.howToSend), copyBox(`cortex server project send "${t.exampleTitle}"`)),
    isOwner() ? fold('howtoshare', t.shareAnother, make('p', null, t.howToShare), copyBox('cortex server project share')) : null,
  );
}

function drawProjects() {
  const t = TEXT[lang];
  if (!shared) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    loadProjects()
      .then(() => view === 'projects' && draw())
      .catch((error) => say(reason(error)));
    return;
  }
  watchProjects();
  const problem = shared.problem ? make('p', { class: 'wrong' }, t.projectErrors[shared.problem]) : null;
  if (!openProject) {
    main.replaceChildren(
      make('section', null, make('h2', null, t.projects), problem, make('p', null, isOwner() ? t.projectsText : t.noSeat), ...(isOwner() ? [make('p', null, t.howToShare), copyBox('cortex server project share')] : [])),
    );
    return;
  }
  const sections = [problem && make('section', null, problem), headSection(), needsYou(), workSection(), changeSection(), decisionSection(), talkSection(), ...(isOwner() ? [peopleSection(), rulesSection()] : [])];
  main.replaceChildren(...sections.filter(Boolean));
}
