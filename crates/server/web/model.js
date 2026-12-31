'use strict';

/** Addresses that answer the requests of Cortex; any other can be typed. */
const PLACES = [
  ['Ollama', 'http://localhost:11434'],
  ['LM Studio', 'http://localhost:1234'],
  ['llama.cpp', 'http://localhost:8080'],
  ['OpenRouter', 'https://openrouter.ai/api/v1'],
  ['OpenAI', 'https://api.openai.com/v1'],
  ['Anthropic', 'https://api.anthropic.com/v1'],
  ['Google Gemini', 'https://generativelanguage.googleapis.com/v1beta/openai'],
  ['DeepSeek', 'https://api.deepseek.com/v1'],
  ['Mistral', 'https://api.mistral.ai/v1'],
];
const SHOWN_NAMES = 10;

/** What is typed for a model that is not connected yet. `names` is null until
 *  the address was asked. */
function blank() {
  return { address: PLACES[0][1], key: '', wanted: '', names: null };
}

/** Each model is chosen independently; the one of the chat also does the work in
 *  WORK that has none of its own. */
const ROLES = {
  chat: { field: 'model', path: '/api/model', typed: blank() },
  search: { field: 'searchModel', path: '/api/search-model', typed: blank() },
  jobs: { field: 'jobsModel', path: '/api/model', typed: blank() },
  news: { field: 'newsModel', path: '/api/model', typed: blank() },
  mail: { field: 'mailModel', path: '/api/model', typed: blank() },
};
const WORK = ['jobs', 'news', 'mail'];
/** Address whose key is being replaced. */
let keyFor = null;

function isFar(address) {
  return address.trim().startsWith('https://');
}

function field(id, title, value, attributes, ontype) {
  const input = make('input', { id, value, spellcheck: 'false', autocomplete: 'off', type: 'text', ...attributes });
  input.addEventListener('input', () => ontype(input.value));
  return [make('label', { for: id }, title), input];
}

function modelSection(name) {
  const t = TEXT[lang];
  const role = ROLES[name];
  const words = t.models[name];
  const model = state[role.field];
  const use = (address, model, key = '') =>
    action(async () => {
      await ask('POST', role.path, { address, name: model, key, for: name });
      role.typed = blank();
      amounts = null;
      await load();
      if (model) say(t.connected(model));
    });
  if (model) return connectedModel(words, model, use);

  const { typed } = role;
  const place = make(
    'select',
    { id: `${name}-place` },
    ...PLACES.map(([title, address]) => make('option', { value: address }, title)),
    make('option', { value: '' }, t.otherPlace),
  );
  place.value = PLACES.some(([, address]) => address === typed.address) ? typed.address : '';
  place.addEventListener('change', () => {
    role.typed = { ...blank(), address: place.value };
    draw();
    document.getElementById(`${name}-${place.value ? 'place' : 'address'}`).focus();
  });
  const far = isFar(typed.address);
  const list = make('ul', { class: 'names' });
  const fillList = () => list.replaceChildren(...modelNames(name, typed, use));
  if (typed.names) fillList();
  return make(
    'section',
    null,
    make('h2', null, words.title),
    make('p', null, words.none),
    make('label', { for: `${name}-place` }, t.place),
    place,
    ...field(`${name}-address`, t.address, typed.address, {}, (value) => {
      // Another place has other models, and must not get this key.
      const changed = isFar(value) !== isFar(typed.address);
      Object.assign(typed, { address: value, names: null });
      list.replaceChildren();
      if (changed) {
        typed.key = '';
        draw();
        const input = document.getElementById(`${name}-address`);
        input.focus();
        input.setSelectionRange(value.length, value.length);
      }
    }),
    ...(far
      ? [
          ...field(`${name}-key`, t.key, typed.key, { type: 'password' }, (value) => (typed.key = value)),
          make('p', null, t.keyText),
          make('p', { class: 'note' }, words.leaves),
        ]
      : []),
    make(
      'button',
      {
        type: 'button',
        onclick: action(async () => {
          const input = { address: typed.address.trim(), key: typed.key };
          typed.names = (await ask('POST', '/api/model/names', input)).names;
          draw();
          document.getElementById(`${name}-wanted`)?.focus();
        }),
      },
      t.search,
    ),
    ...(typed.names
      ? [
          ...field(`${name}-wanted`, t.wanted, typed.wanted, {}, (value) => {
            typed.wanted = value;
            fillList();
          }),
          list,
        ]
      : []),
  );
}

/** The models that fit what is typed, and at the end what is typed itself:
 *  some providers do not list all they have. */
function modelNames(role, typed, use) {
  const t = TEXT[lang];
  const wanted = typed.wanted.trim();
  const fits = typed.names.filter((n) => n.toLowerCase().includes(wanted.toLowerCase()));
  const forTexts = fits.filter((n) => /embed|bge|e5|minilm/i.test(n));
  const all = role === 'search' && forTexts.length ? forTexts : fits;
  const shown = all.slice(0, SHOWN_NAMES);
  if (wanted && !typed.names.includes(wanted)) shown.push(wanted);
  const row = (name) =>
    make(
      'li',
      null,
      make('div', null, name),
      make(
        'button',
        {
          type: 'button',
          class: 'quiet',
          'aria-label': `${t.use}: ${name}`,
          onclick: (event) => use(typed.address.trim(), name, typed.key)(event),
        },
        t.use,
      ),
    );
  if (!shown.length) return [make('li', null, t.noNames)];
  const more = all.length - SHOWN_NAMES;
  return [...shown.map(row), more > 0 ? make('li', null, t.moreModels(more)) : null].filter(Boolean);
}

function connectedModel(words, model, use) {
  const t = TEXT[lang];
  const changing = keyFor === model.address;
  const save = (key) =>
    action(async () => {
      await ask('POST', '/api/model/key', { address: model.address, key });
      keyFor = null;
      await load();
      say(key ? t.keySaved : t.keyRemoved);
    });
  let typed = '';
  return make(
    'section',
    null,
    make(
      'div',
      { class: 'row' },
      make('div', null, make('h2', null, words.title), make('p', null, t.modelOn(model.name, model.address))),
      make('button', { type: 'button', class: 'quiet', onclick: use('', '') }, t.disconnect),
    ),
    ...(model.far
      ? [
          make('p', { class: 'note' }, words.leaves),
          make(
            'div',
            { class: 'row' },
            make('p', null, model.hasKey ? t.keyKept : t.keyMissing),
            make(
              'button',
              {
                type: 'button',
                class: 'quiet',
                'aria-expanded': String(changing),
                onclick: () => {
                  keyFor = changing ? null : model.address;
                  draw();
                },
              },
              model.hasKey ? t.keyChange : t.keyEnter,
            ),
          ),
          ...(changing
            ? [
                ...field(`key-${words.id}`, t.key, '', { type: 'password' }, (value) => (typed = value)),
                make('p', null, t.keyText),
                make(
                  'div',
                  { class: 'row' },
                  make('button', { type: 'button', onclick: (event) => typed.trim() && save(typed)(event) }, t.keySave),
                  model.hasKey
                    ? make('button', { type: 'button', class: 'quiet danger', onclick: save('') }, t.keyRemove)
                    : null,
                ),
              ]
            : []),
        ]
      : []),
  );
}

/** Other models for some work, folded away: most people need one. */
function workModels() {
  const t = TEXT[lang];
  const own = WORK.filter((name) => state[ROLES[name].field]);
  const title = own.length ? `${t.workModels} (${own.length})` : t.workModels;
  return make('section', null, fold('work-models', title, make('p', null, t.workModelsText), ...WORK.map(modelSection)));
}

/** Something is asked of a provider, or was this month. */
function costs() {
  return ['chat', ...WORK].some((name) => state[ROLES[name].field]?.far) || state.spending.read;
}

/** Amounts as they are typed, until they are saved. */
let amounts = null;

function spendingSection() {
  const t = TEXT[lang];
  const spent = state.spending;
  amounts ??= {
    read: spent.price?.read,
    written: spent.price?.written,
    limit: spent.limit,
    others: Object.fromEntries(Object.entries(spent.others).map(([name, price]) => [name, { ...price }])),
  };
  const far = WORK.filter((name) => state[ROLES[name].field]?.far);
  const count = (n) => n.toLocaleString(lang);
  const dollars = spent.dollars.toLocaleString(lang, { style: 'currency', currency: 'USD', maximumFractionDigits: 4 });
  const amount = (name, title, of = amounts, id = name) =>
    field(`amount-${id}`, title, of[name] ?? '', { type: 'number', min: '0', step: 'any' }, (value) => {
      of[name] = value === '' ? null : Number(value);
    });
  const half = (of) => (of.read ?? null) === null !== ((of.written ?? null) === null);
  return make(
    'section',
    null,
    make('h2', null, t.spending),
    make('p', null, t.spent(dollars, count(spent.read), count(spent.written))),
    spent.unpriced ? make('p', { class: 'note' }, t.unpriced(count(spent.unpriced))) : null,
    make('p', null, t.spendingText),
    ...amount('read', t.priceRead),
    ...amount('written', t.priceWritten),
    ...far.flatMap((name) => [
      make('p', null, make('strong', null, t.models[name].title)),
      ...amount('read', t.priceRead, amounts.others[name], `${name}-read`),
      ...amount('written', t.priceWritten, amounts.others[name], `${name}-written`),
    ]),
    ...amount('limit', t.limit),
    make('p', null, t.limitText),
    make(
      'button',
      {
        type: 'button',
        onclick: action(async () => {
          if ([amounts, ...Object.values(amounts.others)].some(half)) throw new Error('amount');
          Object.assign(state, await ask('POST', '/api/spending', amounts));
          amounts = null;
          draw();
          say(t.saved);
        }),
      },
      t.saveAmounts,
    ),
  );
}
