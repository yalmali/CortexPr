'use strict';

function deviceRow(device) {
  const t = TEXT[lang];
  const own = device.id === state.thisDevice;
  let sure = own;
  const button = make(
    'button',
    {
      type: 'button',
      class: 'quiet danger',
      onclick: action(async (b) => {
        if (!sure) {
          sure = true;
          b.textContent = t.sureRemove;
          return;
        }
        await ask('DELETE', `/api/devices/${device.id}`);
        if (own) {
          forget();
        }
        await load();
      }),
    },
    own ? t.signOut : t.remove,
  );
  const name = device.name || '?';
  button.setAttribute('aria-label', `${button.textContent}: ${name}`);
  return make(
    'li',
    null,
    make('div', null, own ? `${name} (${t.thisOne})` : name, make('small', null, t.lastSeen(when(device.lastSeen)))),
    button,
  );
}

/** The code that lets a computer in, until the page is loaded again. */
let code = null;
let codeAddress = '';

function computerSection(choice) {
  const t = TEXT[lang];
  const { on, port, problem } = state.network;
  return make(
    'section',
    null,
    on
      ? choice(t.network, problem ? t.networkProblem(problem) : t.networkOn(port), on, '/api/network')
      : make('div', null, make('h2', null, t.network), make('p', null, t.networkOff)),
    make(
      'details',
      codeAddress ? { open: '' } : null,
      make('summary', null, t.otherAddress),
      ...field('pair-address', t.otherAddressText, codeAddress, {}, (value) => (codeAddress = value)),
    ),
    make(
      'button',
      {
        type: 'button',
        onclick: action(async () => {
          const input = codeAddress.trim() ? { address: codeAddress.trim() } : {};
          code = (await ask('POST', '/api/pair', input)).code;
          await load();
        }),
      },
      t.pair,
    ),
    code ? make('div', null, make('p', null, t.pairText), copyBox(`cortex server connect ${code}`)) : null,
  );
}

function stopButton() {
  const t = TEXT[lang];
  let sure = false;
  return make(
    'button',
    {
      type: 'button',
      class: 'quiet danger',
      onclick: action(async (b) => {
        if (!sure) {
          sure = true;
          b.textContent = t.sureStop;
          return;
        }
        await ask('POST', '/api/stop');
        main.replaceChildren(make('section', null, make('h2', null, t.stopped)));
      }),
    },
    t.stop,
  );
}

function copyBox(text) {
  const t = TEXT[lang];
  return make(
    'div',
    null,
    make('code', null, text),
    make(
      'button',
      {
        type: 'button',
        class: 'quiet',
        onclick: action(async () => {
          await navigator.clipboard.writeText(text);
          say(t.copied);
        }),
      },
      t.copy,
    ),
  );
}

/** What is known about a newer version, and what the last press did. */
let update = null;

function updateSection() {
  const t = TEXT[lang];
  const u = t.upgrade;
  if (!update) {
    ask('GET', '/api/update').then((answer) => {
      update = answer;
      if (view === 'server') draw();
    }, (error) => say(reason(error)));
    return null;
  }
  const change = async (what) => {
    update = await ask('POST', '/api/update', { do: what });
    state.newer = update.newer?.version;
    draw();
  };
  const press = (what) => action(() => change(what));
  /** The second press does it. */
  const sure = (text, question, what) => {
    let asked = false;
    const onclick = action(async (button) => {
      if (!asked) {
        asked = true;
        button.textContent = `${text}?`;
        button.before(make('p', { role: 'status' }, question));
        return;
      }
      button.textContent = u.busy;
      await change(what);
    });
    return make('button', { type: 'button', class: what === 'back' ? 'quiet' : '', onclick }, text);
  };
  const { newer, off, set, before, place, problem, command } = update;
  const waits = 'restarts' in update;
  let found = null;
  if (newer) {
    found = make(
      'div',
      null,
      make('h2', null, u.newer(newer.version)),
      make('p', { class: 'lines' }, newer.notes[lang] || ''),
      place === 'system' ? make('p', null, u.bySystem) : null,
      place === 'built' ? make('p', null, u.built) : null,
      place !== 'system' && place !== 'built' && !waits ? sure(u.install, u.sure, 'install') : null,
    );
  } else if (problem) {
    found = make('p', null, u.failed(problem));
  } else if (update.answeredAt) {
    found = make('p', null, u.none(when(update.answeredAt)));
  }
  return make(
    'section',
    null,
    make(
      'div',
      { class: 'row' },
      make('div', null, make('h2', null, u.title), make('p', null, u.version(update.version))),
      set ? make('button', { type: 'button', class: 'quiet', onclick: press('look') }, u.look) : null,
    ),
    set ? null : make('p', null, u.notSet),
    waits ? make('p', { role: 'status' }, u.waitsServer) : null,
    command ? make('div', null, make('p', null, u.command), copyBox(command)) : null,
    found,
    before && !waits ? sure(u.back(before), u.sureBack, 'back') : null,
    set
      ? make(
          'div',
          { class: 'row' },
          make('div', null, make('h2', null, u.weekly), make('p', null, u.weeklyText)),
          make(
            'button',
            { type: 'button', class: off ? '' : 'quiet', 'aria-label': `${u.weekly}: ${off ? t.turnOn : t.turnOff}`, onclick: press(off ? 'on' : 'off') },
            off ? t.turnOn : t.turnOff,
          ),
        )
      : null,
  );
}

/** Everything about the server itself. */
function drawServer() {
  const t = TEXT[lang];
  const choice = (title, text, on, path) =>
    make(
      'div',
      { class: 'row' },
      make('div', null, make('h2', null, title), make('p', null, text)),
      on === null
        ? null
        : make(
            'button',
            {
              type: 'button',
              class: on ? 'quiet' : '',
              'aria-label': `${title}: ${on ? t.turnOff : t.turnOn}`,
              onclick: action(async () => {
                await ask('POST', path, { on: !on });
                await load();
              }),
            },
            on ? t.turnOff : t.turnOn,
          ),
    );
  const boot = state.startsAtBoot;
  const opens = state.opensPageAtStart;
  const add = make(
    'button',
    {
      type: 'button',
      class: 'quiet',
      onclick: action(async () => {
        const made = await ask('POST', '/api/link');
        link = `${location.origin}/#link=${made.link}`;
        draw();
      }),
    },
    t.add,
  );
  const shown = state.backups.slice(0, 5);
  // Left out, not written as the word "null".
  const parts = [
    make(
      'section',
      null,
      make('div', { class: 'row' }, make('h2', { class: 'running' }, t.running), stopButton()),
      make('p', null, `${t.since(duration(state.upSeconds))} · Cortex ${state.version}`),
    ),
    make(
      'section',
      null,
      choice(
        t.boot,
        !state.canStartAtBoot ? t.bootNo : boot ? t.bootOn : t.bootOff,
        state.canStartAtBoot ? boot : null,
        '/api/boot',
      ),
      boot ? choice(t.pageAtStart, opens ? t.pageAtStartOn : t.pageAtStartOff, opens, '/api/page-at-start') : null,
    ),
    updateSection(),
    modelSection('chat'),
    agentSection(),
    state.model?.far || state.spending.read ? spendingSection() : null,
    modelSection('search'),
    computerSection(choice),
    make(
      'section',
      null,
      make('div', { class: 'row' }, make('h2', null, t.devices), add),
      link
        ? make(
            'div',
            null,
            make('p', null, t.linkText),
            copyBox(link),
            make('p', null, t.tunnel),
            copyBox(`ssh -L ${location.port}:127.0.0.1:${state.port} ${lang === 'tr' ? 'SUNUCU' : 'SERVER'}`),
          )
        : null,
      make('ul', null, ...state.devices.map(deviceRow)),
    ),
    make(
      'section',
      null,
      make(
        'div',
        { class: 'row' },
        make('h2', null, t.backup),
        make(
          'button',
          {
            type: 'button',
            onclick: action(async () => {
              await ask('POST', '/api/backup');
              say(t.backupDone);
              await load();
            }),
          },
          t.backupNow,
        ),
      ),
      shown.length
        ? make(
            'ul',
            null,
            ...shown.map((b) => make('li', null, make('div', null, when(b.createdAt), make('small', null, b.name)))),
          )
        : make('p', null, t.backupNone),
      state.backups.length > shown.length
        ? make('p', null, t.more(state.backups.length - shown.length))
        : null,
    ),
  ];
  main.replaceChildren(...parts.filter(Boolean));
}
