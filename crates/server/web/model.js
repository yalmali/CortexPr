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

/** The two models; they are chosen independently of each other. */
const ROLES = {
  chat: { field: 'model', path: '/api/model', typed: blank() },
  search: { field: 'searchModel', path: '/api/search-model', typed: blank() },
};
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
      await ask('POST', role.path, { address, name: model, key });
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

/** Amounts as they are typed, until they are saved. */
let amounts = null;

function spendingSection() {
  const t = TEXT[lang];
  const spent = state.spending;
  amounts ??= { read: spent.price?.read, written: spent.price?.written, limit: spent.limit };
  const count = (n) => n.toLocaleString(lang);
  const dollars = spent.dollars.toLocaleString(lang, { style: 'currency', currency: 'USD', maximumFractionDigits: 4 });
  const amount = (name, title) =>
    field(`amount-${name}`, title, amounts[name] ?? '', { type: 'number', min: '0', step: 'any' }, (value) => {
      amounts[name] = value === '' ? null : Number(value);
    });
  return make(
    'section',
    null,
    make('h2', null, t.spending),
    make('p', null, t.spent(dollars, count(spent.read), count(spent.written))),
    spent.unpriced ? make('p', { class: 'note' }, t.unpriced(count(spent.unpriced))) : null,
    make('p', null, t.spendingText),
    ...amount('read', t.priceRead),
    ...amount('written', t.priceWritten),
    ...amount('limit', t.limit),
    make('p', null, t.limitText),
    make(
      'button',
      {
        type: 'button',
        onclick: action(async () => {
          if ((amounts.read ?? null) === null !== ((amounts.written ?? null) === null)) throw new Error('amount');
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
