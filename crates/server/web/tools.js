'use strict';

const TOOL_SIGN = { works: '🟢', broken: '🔴', off: '⚪', new: '⚪' };

/** Connected programs and skills, once somebody looked. */
let programs = null;
let skills = null;
let openProgram = null;
let openSkill = null;
let newProgram = { network: true };
let newSkill = {};

function forgetTools() {
  forgetPacks();
  programs = null;
  skills = null;
  openProgram = null;
  openSkill = null;
  newProgram = { network: true };
  newSkill = {};
}

async function loadTools() {
  const [one, two] = await Promise.all([ask('GET', '/api/connections'), ask('GET', '/api/skills'), loadPacks()]);
  programs = one.connections;
  skills = two.skills;
  if (view === 'tools') draw();
}

function lines(text) {
  return (text ?? '').split('\n').map((line) => line.trim()).filter(Boolean);
}

function programState(program) {
  return program.on ? program.state || 'new' : 'off';
}

function toolRow(program, tool) {
  const t = TEXT[lang];
  const decide = async (use) => {
    await ask('POST', `/api/connections/${program.id}/tools`, { tool: tool.name, use });
    await loadTools();
  };
  const uses = ['ask', 'free', 'off'].map((use) => {
    const chosen = make('button', { type: 'button', class: tool.use === use ? '' : 'quiet', 'aria-pressed': String(tool.use === use), onclick: action(() => decide(use)) }, t.toolUses[use]);
    return chosen;
  });
  return make(
    'li',
    { class: 'file' },
    make('span', { class: 'name' }, make('span', null, make('strong', null, tool.name), tool.onlyReads ? make('small', null, t.toolReads) : null)),
    tool.use === 'new' ? make('p', { class: 'wrong' }, t.toolUses.new) : null,
    make('p', { class: 'text' }, exact(tool.description)),
    make('div', { class: 'actions', role: 'group', 'aria-label': tool.name }, ...uses),
  );
}

function programDetails(program) {
  const t = TEXT[lang];
  const send = (body) => async () => {
    await ask('POST', `/api/connections/${program.id}`, body);
    await loadTools();
  };
  const secret = {};
  const folders = { folders: program.folders.join('\n') };
  const isProgram = !program.url;
  return [
    make('p', { class: 'note address' }, exact(program.command || program.url)),
    make(
      'div',
      { class: 'actions' },
      program.on
        ? button(t.toolCheck, async () => {
            await ask('POST', `/api/connections/${program.id}/check`);
            await loadTools();
          })
        : null,
      button(program.on ? t.turnOff : t.turnOn, send({ on: !program.on })),
      button(
        t.remove,
        async () => {
          if (!confirm(t.removeTool(program.name))) return;
          await ask('DELETE', `/api/connections/${program.id}`);
          await loadTools();
        },
        'quiet danger',
      ),
    ),
    fold(
      `program-${program.id}`,
      t.toolMore,
      ...program.secrets.map((name) =>
        make(
          'div',
          { class: 'actions' },
          make('code', null, name),
          button(
            t.remove,
            async () => {
              await ask('POST', `/api/connections/${program.id}/secret`, { name, secret: '' });
              await loadTools();
            },
            'quiet danger',
          ),
        ),
      ),
      input(secret, 'name', t.toolSecretName),
      input(secret, 'secret', t.toolSecret, { type: 'password', autocomplete: 'new-password' }),
      button(t.save, async () => {
        await ask('POST', `/api/connections/${program.id}/secret`, secret);
        await ask('POST', `/api/connections/${program.id}/check`);
        await loadTools();
        say(t.saved);
      }),
      ...(isProgram
        ? [
            input(folders, 'folders', t.toolFolders, { type: 'textarea' }),
            button(t.saveFolders, async () => {
              await send({ folders: lines(folders.folders) })();
              say(t.saved);
            }),
            tick(t.toolNetwork, program.network, (network) => send({ network })().catch((error) => say(reason(error)))),
          ]
        : []),
    ),
    program.tools.length ? make('p', { class: 'note' }, t.toolFreeText) : null,
    program.tools.length ? make('ul', null, ...program.tools.map((tool) => toolRow(program, tool))) : null,
  ];
}

function programRow(program) {
  const t = TEXT[lang];
  const open = openProgram === program.id;
  const state = programState(program);
  const news = program.tools.filter((tool) => tool.use === 'new').length;
  const about = [t.toolStates[state], program.okAt ? t.lastWorked(when(program.okAt)) : null, t.toolCount(program.tools.length), news ? t.toolNew(news) : null];
  const toggle = () => {
    openProgram = open ? null : program.id;
    draw();
  };
  return make(
    'li',
    { class: 'file' },
    make('button', { type: 'button', class: 'name', 'aria-expanded': String(open), onclick: toggle }, make('span', { 'aria-hidden': 'true' }, TOOL_SIGN[state]), make('span', null, program.name, make('small', null, about.filter(Boolean).join(' · ')))),
    program.problem ? make('p', { class: 'wrong' }, t.toolProblems[program.problem] ?? exact(program.problem)) : null,
    ...(open ? programDetails(program) : []),
  );
}

function programSection() {
  const t = TEXT[lang];
  const list = {};
  const add = async () => {
    const { name, place = '', secretName, secret, folders, network } = newProgram;
    const where = /^https?:\/\//.test(place.trim()) ? { url: place } : { command: place };
    const secrets = secretName ? { [secretName.trim()]: secret ?? '' } : {};
    say(t.lookingThere);
    const made = await ask('POST', '/api/connections', { name, ...where, secrets, folders: lines(folders), network });
    newProgram = { network: true };
    openProgram = made.id;
    say(made.state === 'works' ? t.sourceAdded(made.name) : `${t.toolStates.broken}: ${t.toolProblems[made.problem] ?? made.problem}`);
    await loadTools();
  };
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.toolPrograms),
    make('p', null, t.toolText),
    programs.length ? make('ul', null, ...programs.map(programRow)) : make('p', null, t.noTools),
    input(newProgram, 'name', t.toolName, { maxlength: '40' }),
    input(newProgram, 'place', t.toolPlace, { placeholder: 'npx -y @modelcontextprotocol/server-everything', spellcheck: 'false' }),
    fold(
      'new-program',
      t.toolMore,
      input(newProgram, 'secretName', t.toolSecretName, { placeholder: 'API_KEY' }),
      input(newProgram, 'secret', t.toolSecret, { type: 'password', autocomplete: 'new-password' }),
      make('p', { class: 'note' }, t.toolSecretText),
      input(newProgram, 'folders', t.toolFolders, { type: 'textarea' }),
      tick(t.toolNetwork, newProgram.network, (on) => (newProgram.network = on)),
    ),
    make('div', { class: 'actions' }, button(t.connectTool, add, '')),
    fold(
      'program-list',
      t.toolList,
      input(list, 'text', 'mcpServers', { type: 'textarea' }),
      button(t.connectTool, async () => {
        say(t.lookingThere);
        const told = await ask('POST', '/api/connections/list', list);
        await loadTools();
        say(t.toolListRead(told.added.length, told.refused.length));
      }),
    ),
  );
}

function skillRow(skill) {
  const t = TEXT[lang];
  const open = openSkill?.id === skill.id;
  const change = (body) => async () => {
    await ask('POST', `/api/skills/${skill.id}`, body);
    await loadTools();
  };
  const toggle = action(async () => {
    openSkill = open ? null : { id: skill.id, ...(await ask('GET', `/api/skills/${skill.id}`)) };
    draw();
  });
  return make(
    'li',
    { class: 'file' },
    make('button', { type: 'button', class: 'name', 'aria-expanded': String(open), onclick: toggle }, make('span', null, skill.name, make('small', null, [skill.on ? null : t.isOff, skill.about].filter(Boolean).join(' · ')))),
    skill.changed ? make('p', { class: 'wrong' }, t.skillChanged) : null,
    skill.careful ? make('p', { class: 'wrong' }, t.skillCareful) : null,
    ...(open
      ? [
          make('p', { class: 'note address' }, exact(skill.place)),
          make('pre', { tabindex: '0' }, exact(openSkill.text)),
          openSkill.files.length > 1 ? make('p', { class: 'note' }, openSkill.files.map(exact).join(', ')) : null,
          make(
            'div',
            { class: 'actions' },
            skill.changed ? button(t.skillAccept, change({ accept: true }), '') : null,
            button(skill.on ? t.turnOff : t.turnOn, change({ on: !skill.on })),
            button(t.skillUpdate, async () => {
              await ask('POST', '/api/skills', { place: skill.place, names: [skill.name] });
              openSkill = null;
              await loadTools();
              say(t.saved);
            }),
            button(
              t.remove,
              async () => {
                if (!confirm(t.removeSkill(skill.name))) return;
                await ask('DELETE', `/api/skills/${skill.id}`);
                await loadTools();
              },
              'quiet danger',
            ),
          ),
        ]
      : []),
  );
}

function skillSection() {
  const t = TEXT[lang];
  const add = async (names) => {
    say(t.lookingThere);
    const told = await ask('POST', '/api/skills', { place: newSkill.place, names });
    if (told.added || names) {
      newSkill = {};
      say(t.skillAdded(told.added));
      await loadTools();
    } else {
      newSkill.found = told.found;
      newSkill.names = new Set();
      message.textContent = '';
      draw();
    }
  };
  const choice = (one) =>
    make(
      'li',
      null,
      tick(one.name, newSkill.names.has(one.name), (on) => newSkill.names[on ? 'add' : 'delete'](one.name)),
      make('p', { class: 'note' }, one.about),
      one.careful ? make('p', { class: 'wrong' }, t.skillCareful) : null,
    );
  return make(
    'section',
    { class: 'form' },
    make('h2', null, t.skills),
    make('p', null, t.skillText),
    skills.length ? make('ul', null, ...skills.map(skillRow)) : make('p', null, t.noSkills),
    input(newSkill, 'place', t.skillPlace, { spellcheck: 'false' }),
    ...(newSkill.found
      ? [make('p', null, t.skillsFound(newSkill.found.length)), make('ul', null, ...newSkill.found.map(choice)), button(t.addChosen, () => add([...newSkill.names]), '')]
      : [make('div', { class: 'actions' }, button(t.addSkill, () => add(), ''))]),
  );
}

function drawTools() {
  const t = TEXT[lang];
  if (!programs) {
    main.replaceChildren(make('section', null, make('p', null, t.loading)));
    loadTools().catch((error) => say(reason(error)));
    return;
  }
  main.replaceChildren(packSection(), programSection(), skillSection());
}
