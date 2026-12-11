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
      if (problemsIn(converted.text)) return render(modules, artifact, converted.text, true);
      surface = converted.text;
    }
    answer = call(modules, artifact, 'check_json', [input.terms, surface]);
  }
  if (!answer.ok) return { ok: false, code: answer.code, message: answer.message };
  return render(modules, artifact, answer.text, problemsIn(answer.text) !== null);
}

function render(modules, artifact, json, invalid) {
  const rendered = call(modules, artifact, 'render_text', [json]);
  if (!rendered.ok) return { ok: false, code: rendered.code, message: rendered.message };
  let report = rendered.text;
  // Every result shown here is unsigned: the browser has no key.
  if (!invalid && !report.includes(UNSIGNED)) report = `${report.replace(/\n*$/, '\n\n')}${UNSIGNED}\n`;
  return { ok: true, invalid, json, report };
}

// ---- Page wiring: only when the page has the terms controls. --------------------------------
function wire() {
  const form = document.querySelector('#terms-check');
  const report = document.querySelector('#terms-report');
  const status = document.querySelector('#terms-status');
  const download = document.querySelector('#terms-download');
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
}

if (typeof document !== 'undefined') wire();
