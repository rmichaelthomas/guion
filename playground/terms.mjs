// Data terms in the browser: the `packages/terms` checker, compiled to `terms.gub`, run on the
// shared VM (browser ABI 1.0) with no capabilities. The files a visitor picks are read with
// FileReader and passed to the checker as text; nothing here sends them anywhere. The
// functions above the page wiring are DOM-free so Node can test them.

import { loadModules, run } from './loader.mjs';

/** Steps and sizes for one call: the VM's raised ceilings (50,000,000 steps, 1,000,000 bytes per text). */
export const TERMS_LIMITS = Object.freeze({ steps: 50_000_000, outputBytes: 65536, allowRaisedSteps: true, allowRaisedSizes: true });
export const MAX_FILE_BYTES = 1_000_000;
export const UNSIGNED = 'Unsigned. Signed results come from `guion terms check --sign`.';

/** Run one entry of the checker with text arguments. The answer is text, or `{ ok: false }` with a reason. */
export function call(modules, artifact, entry, args) {
  for (const argument of args) {
    if (new TextEncoder().encode(argument).byteLength > MAX_FILE_BYTES) {
      return { ok: false, code: 'E_TOO_LARGE', message: `A file is over ${MAX_FILE_BYTES.toLocaleString('en-US')} bytes, more than the browser checker takes. Run \`guion terms check\` instead.` };
    }
  }
  const outcome = run(modules, artifact, TERMS_LIMITS, { entry, arguments: args });
  if (!outcome.ok) return { ok: false, code: outcome.code, message: outcome.message };
  return { ok: true, text: outcome.value };
}

const problemsIn = (text) => {
  try {
    const value = JSON.parse(text);
    return value && value.ok === false && Array.isArray(value.errors) ? value : null;
  } catch {
    return null;
  }
};

/**
 * One check. `input` is `{ mode: 'surface', terms, surface }`, `{ mode: 'cutter', terms, catalog,
 * system }` or `{ mode: 'diff', old, new }`. Gives `{ ok, json, report, problems }`: `json` is the
 * result (or the problems) as the checker wrote it, `report` the checker's own rendering.
 */
export function evaluate(modules, artifact, input) {
  let answer;
  if (input.mode === 'diff') {
    answer = call(modules, artifact, 'diff_json', [input.old, input.new]);
  } else {
    let surface = input.surface;
    if (input.mode === 'cutter') {
      const converted = call(modules, artifact, 'cutter_to_surface', [input.catalog, input.terms, input.system]);
      if (!converted.ok) return { ok: false, code: converted.code, message: converted.message };
      if (problemsIn(converted.text)) return render(modules, artifact, converted.text, true, input.terms);
      surface = converted.text;
    }
    answer = call(modules, artifact, 'check_json', [input.terms, surface]);
  }
  if (!answer.ok) return { ok: false, code: answer.code, message: answer.message };
  return render(modules, artifact, answer.text, problemsIn(answer.text) !== null, input.mode === 'diff' ? undefined : input.terms);
}

function render(modules, artifact, json, invalid, terms) {
  const rendered = call(modules, artifact, 'render_text', [json]);
  if (!rendered.ok) return { ok: false, code: rendered.code, message: rendered.message };
  let report = rendered.text;
  // Every result shown here is unsigned: the browser has no key.
  if (!invalid && !report.includes(UNSIGNED)) report = `${report.replace(/\n*$/, '\n\n')}${UNSIGNED}\n`;
  // The terms in plain sentences, shown beside the result they decided.
  const explained = terms === undefined || invalid ? null : call(modules, artifact, 'explain', [terms]);
  return { ok: true, invalid, json, report, explain: explained?.ok ? explained.text : null };
}

// ---- The terms form: rows of rules written out as terms.toml. --------------------------------

const tomlText = (value) => JSON.stringify(String(value));

/**
 * Write the form as `terms.toml` (format 1). `form` is `{ owner, version, summary, rules }`, each
 * rule `{ effect: 'permit' | 'forbid', data, kind, target, targetKey, because }`. Gives the text
 * and, for every line, the rule it belongs to (`-1` for the [terms] table), so a problem the
 * checker reports by line can be shown beside the row that caused it.
 */
export function termsToml(form) {
  const lines = [];
  const owners = [];
  const add = (line, row) => { lines.push(line); owners.push(row); };
  add('[terms]', -1);
  add('format = 1', -1);
  add(`owner = ${tomlText(form.owner ?? '')}`, -1);
  add(`version = ${/^[0-9]+$/.test(String(form.version ?? '').trim()) ? String(form.version).trim() : tomlText(form.version ?? '')}`, -1);
  if (String(form.summary ?? '').trim() !== '') add(`summary = ${tomlText(form.summary.trim())}`, -1);
  (form.rules ?? []).forEach((rule, row) => {
    add('', row);
    add(`[[${rule.effect === 'forbid' ? 'forbid' : 'permit'}]]`, row);
    add(`data = ${tomlText(String(rule.data ?? '').trim())}`, row);
    const target = String(rule.target ?? '').trim();
    const to = [`kind = ${tomlText(rule.kind ?? '')}`];
    if (target !== '' && rule.targetKey) to.push(`${rule.targetKey} = ${tomlText(target)}`);
    add(`to = { ${to.join(', ')} }`, row);
    add(`because = ${tomlText(String(rule.because ?? '').trim())}`, row);
  });
  return { text: `${lines.join('\n')}\n`, owners };
}

/** The problems of `validate`'s answer, each with the form row it belongs to (-1 for owner, version and summary). */
export function formProblems(validateAnswer, owners) {
  const value = JSON.parse(validateAnswer);
  if (value.ok === true) return [];
  return value.errors.map((problem) => ({
    row: problem.line >= 1 && problem.line <= owners.length ? owners[problem.line - 1] : -1,
    code: problem.code,
    message: problem.message.replace(/^line \d+: /, ''),
  }));
}

/** Validate and explain a form: `{ toml, problems, explain }`. */
export function checkForm(modules, artifact, form) {
  const { text, owners } = termsToml(form);
  const validated = call(modules, artifact, 'validate', [text]);
  if (!validated.ok) return { ok: false, code: validated.code, message: validated.message };
  const problems = formProblems(validated.text, owners);
  const explained = problems.length === 0 ? call(modules, artifact, 'explain', [text]) : null;
  return { ok: true, toml: text, problems, explain: explained?.ok ? explained.text : null };
}

// ---- Page wiring: only when the page has the terms controls. --------------------------------
function wire() {
  const form = document.querySelector('#terms-check');
  const report = document.querySelector('#terms-report');
  const status = document.querySelector('#terms-status');
  const download = document.querySelector('#terms-download');
  const explainOut = document.querySelector('#terms-explain');
  if (!form || !report || !status) return;

  let loading = null;
  const base = (name) => new URL(name, import.meta.url);
  const fetchBytes = async (name) => {
    const response = await fetch(base(name));
    if (!response.ok) throw new Error(`${name} returned ${response.status}`);
    return new Uint8Array(await response.arrayBuffer());
  };
  // The page's own two assets, fetched once on the first check. Nothing else is requested.
  const checkerOnce = () => (loading ??= Promise.all([fetchBytes('guion_vm.wasm'), fetchBytes('terms.gub')])
    .then(async ([vmBytes, artifact]) => ({ modules: await loadModules(null, vmBytes), artifact }))
    .catch((error) => { loading = null; throw error; }));

  const readFile = (input) => new Promise((resolve, reject) => {
    const file = input?.files?.[0];
    if (!file) { resolve(null); return; }
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error(`could not read ${file.name}`));
    reader.readAsText(file);
  });

  let downloadUrl = null;
  const offer = (json, name) => {
    if (!download) return;
    if (downloadUrl) URL.revokeObjectURL(downloadUrl);
    downloadUrl = URL.createObjectURL(new Blob([`${json}\n`], { type: 'application/json' }));
    download.href = downloadUrl;
    download.download = name;
    download.hidden = false;
  };

  const mode = () => form.querySelector('input[name="terms-mode"]:checked')?.value ?? 'surface';
  form.dataset.ready = 'true';
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const button = form.querySelector('button[type="submit"]');
    if (button) button.disabled = true;
    if (download) download.hidden = true;
    status.textContent = 'Reading the files…';
    try {
      const chosen = mode();
      const files = {
        terms: await readFile(form.querySelector('#terms-file')),
        surface: await readFile(form.querySelector('#terms-surface')),
        catalog: await readFile(form.querySelector('#terms-catalog')),
        old: await readFile(form.querySelector('#terms-old')),
        new: await readFile(form.querySelector('#terms-new')),
      };
      const missing = chosen === 'diff'
        ? ['old', 'new'].filter((name) => files[name] === null)
        : ['terms', chosen === 'cutter' ? 'catalog' : 'surface'].filter((name) => files[name] === null);
      if (missing.length > 0) {
        status.textContent = `Pick a file for: ${missing.join(', ')}.`;
        return;
      }
      const system = form.querySelector('#terms-system')?.value.trim() ?? '';
      if (chosen === 'cutter' && system === '') {
        status.textContent = 'Name the system: the [systems.NAME] table in the terms that lists this repository’s files.';
        return;
      }
      status.textContent = 'Checking, in this browser…';
      const { modules, artifact } = await checkerOnce();
      const outcome = evaluate(modules, artifact, { mode: chosen, ...files, system });
      if (!outcome.ok) {
        report.textContent = '';
        status.textContent = `The checker stopped: ${outcome.message ?? outcome.code}`;
        return;
      }
      report.textContent = outcome.report;
      report.dataset.state = outcome.invalid ? 'error' : 'ok';
      if (explainOut) explainOut.textContent = outcome.explain ?? '';
      status.textContent = outcome.invalid
        ? 'These files are not valid. Each problem says what to write instead.'
        : 'Checked in this browser. Nothing was sent anywhere.';
      offer(outcome.json, outcome.invalid ? 'problems.json' : chosen === 'diff' ? 'diff.json' : 'result.json');
    } catch (error) {
      status.textContent = `The checker did not load. (${error.message ?? error})`;
    } finally {
      if (button) button.disabled = false;
    }
  });

  wireForm(checkerOnce);
}

// The terms form: rows written out as terms.toml, checked here, offered as a download.
function wireForm(checkerOnce) {
  const writer = document.querySelector('#terms-writer');
  const rows = document.querySelector('#tf-rules');
  const template = document.querySelector('#tf-rule');
  const status = document.querySelector('#tf-status');
  const output = document.querySelector('#tf-explain');
  const download = document.querySelector('#tf-download');
  if (!writer || !rows || !template || !status) return;

  const syncTarget = (row) => {
    const option = row.querySelector('.tf-kind').selectedOptions[0];
    const key = option?.dataset.target ?? '';
    const target = row.querySelector('.tf-target');
    target.disabled = key === '';
    target.placeholder = key === '' ? 'no target for this kind' : `${key} (leave empty for every ${key})`;
    if (key === '') target.value = '';
  };
  const addRow = () => {
    const row = template.content.firstElementChild.cloneNode(true);
    row.querySelector('.tf-kind').addEventListener('change', () => syncTarget(row));
    row.querySelector('.tf-remove').addEventListener('click', () => row.remove());
    rows.append(row);
    syncTarget(row);
    return row;
  };
  document.querySelector('#tf-add')?.addEventListener('click', () => addRow().querySelector('.tf-data').focus());
  if (rows.children.length === 0) addRow();

  const read = () => ({
    owner: writer.querySelector('#tf-owner').value,
    version: writer.querySelector('#tf-version').value,
    summary: writer.querySelector('#tf-summary').value,
    rules: [...rows.children].map((row) => ({
      effect: row.querySelector('.tf-effect').value,
      data: row.querySelector('.tf-data').value,
      kind: row.querySelector('.tf-kind').value,
      targetKey: row.querySelector('.tf-kind').selectedOptions[0]?.dataset.target ?? '',
      target: row.querySelector('.tf-target').value,
      because: row.querySelector('.tf-because').value,
    })),
  });

  let downloadUrl = null;
  writer.dataset.ready = 'true';
  writer.addEventListener('submit', async (event) => {
    event.preventDefault();
    for (const old of writer.querySelectorAll('.tf-error')) old.remove();
    if (download) download.hidden = true;
    if (output) output.textContent = '';
    status.textContent = 'Checking the terms, in this browser…';
    try {
      const { modules, artifact } = await checkerOnce();
      const checked = checkForm(modules, artifact, read());
      if (!checked.ok) {
        status.textContent = `The checker stopped: ${checked.message ?? checked.code}`;
        return;
      }
      if (checked.problems.length > 0) {
        for (const problem of checked.problems) {
          const note = document.createElement('p');
          note.className = 'tf-error';
          note.setAttribute('role', 'alert');
          note.textContent = problem.message;
          const row = problem.row >= 0 ? rows.children[problem.row] : null;
          (row ?? writer.querySelector('.tf-head')).append(note);
        }
        status.textContent = `Not yet: ${checked.problems.length === 1 ? 'one problem' : `${checked.problems.length} problems`}, shown beside the rule it belongs to.`;
        return;
      }
      if (output) output.textContent = checked.explain ?? '';
      status.textContent = 'These terms are valid. Download them as terms.toml and keep them with your data.';
      if (download) {
        if (downloadUrl) URL.revokeObjectURL(downloadUrl);
        downloadUrl = URL.createObjectURL(new Blob([checked.toml], { type: 'application/toml' }));
        download.href = downloadUrl;
        download.download = 'terms.toml';
        download.hidden = false;
      }
    } catch (error) {
      status.textContent = `The checker did not load. (${error.message ?? error})`;
    }
  });
}

if (typeof document !== 'undefined') wire();
