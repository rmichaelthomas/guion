import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { REPO_ROOT, SITE_ROOT } from '../tools/lib/paths.mjs';
import { loadModules } from '../src/playground/loader.mjs';
import { evaluate, call, checkForm, termsToml, UNSIGNED, TERMS_LIMITS } from '../src/playground/terms.mjs';

const PLAYGROUND = path.join(SITE_ROOT, 'public', 'playground');
const FIXTURES = path.join(REPO_ROOT, 'crates', 'cli', 'tests', 'fixtures', 'terms');
const fixture = (name) => readFile(path.join(FIXTURES, name), 'utf8');
const binary = path.join(REPO_ROOT, 'target', 'release', 'guion');

// Every network API a page could use; the checker must touch none of them.
const requests = [];
for (const name of ['fetch', 'XMLHttpRequest', 'WebSocket', 'EventSource']) {
  globalThis[name] = (...args) => { requests.push([name, String(args[0])]); throw new Error(`${name} was called`); };
}

const modules = await loadModules(null, await readFile(path.join(PLAYGROUND, 'guion_vm.wasm')));
const artifact = await readFile(path.join(PLAYGROUND, 'terms.gub'));

test('the checker artifact fits the browser VM', () => {
  assert.ok(artifact.byteLength < 1024 * 1024, `${artifact.byteLength} bytes`);
  assert.deepEqual(TERMS_LIMITS, { steps: 50_000_000, outputBytes: 65536, allowRaisedSteps: true, allowRaisedSizes: true });
});

test('a declared surface is checked and stated, not verified', async () => {
  const outcome = evaluate(modules, artifact, { mode: 'surface', terms: await fixture('youth_terms.toml'), surface: await fixture('surface_declared.json') });
  assert.equal(outcome.ok, true, JSON.stringify(outcome));
  assert.equal(outcome.invalid, false);
  assert.match(outcome.report, /stated by .*, not verified/);
  assert.ok(outcome.report.includes(UNSIGNED));
  assert.equal(JSON.parse(outcome.json).result, 1);
});

test('a Cutter catalog is checked as may reach', async () => {
  const outcome = evaluate(modules, artifact, {
    mode: 'cutter', terms: await fixture('youth_terms_systems.toml'), catalog: await fixture('cutter_catalog.json'), system: 'records_app',
  });
  assert.equal(outcome.ok, true, JSON.stringify(outcome));
  assert.match(outcome.report, /may reach/);
  assert.doesNotMatch(outcome.report, / flows /);
  assert.equal(JSON.parse(outcome.json).subject.kind, 'cutter');
});

test('invalid terms give the problems, each with its line', async () => {
  const outcome = evaluate(modules, artifact, { mode: 'surface', terms: await fixture('conflict.toml'), surface: await fixture('surface_declared.json') });
  assert.equal(outcome.ok, true);
  assert.equal(outcome.invalid, true);
  assert.match(outcome.report, /E_TERMS_CONFLICT line 11:/);
});

test('two results are compared', async () => {
  const terms = await fixture('youth_terms.toml');
  const surface = JSON.parse(await fixture('surface_declared.json'));
  const before = evaluate(modules, artifact, { mode: 'surface', terms, surface: JSON.stringify(surface) });
  surface.flows.push({ data: 'youth_record', sink: { kind: 'network.http', target: 'new.example.net', computed: false }, confidence: 'declared', path: ['export'], span: 'runbook' });
  const after = evaluate(modules, artifact, { mode: 'surface', terms, surface: JSON.stringify(surface) });
  const diff = evaluate(modules, artifact, { mode: 'diff', old: before.json, new: after.json });
  assert.equal(diff.ok, true, JSON.stringify(diff));
  assert.equal(JSON.parse(diff.json).widening, true);
  assert.match(diff.report, /new\.example\.net/);
});

test('a file over the browser limit is refused in plain words', () => {
  const outcome = call(modules, artifact, 'validate', ['x'.repeat(1_000_001)]);
  assert.equal(outcome.ok, false);
  assert.match(outcome.message, /guion terms check/);
});

// Round trip: form -> terms.toml -> validate ok -> explain gives back the sentences entered.
const FORM = {
  owner: 'Riverside Youth League',
  version: '2',
  summary: 'How participant records may be used.',
  rules: [
    { effect: 'permit', data: 'youth_record', kind: 'network.http', targetKey: 'host', target: 'records.example.org', because: 'The system of record we chose.' },
    { effect: 'forbid', data: 'youth_record', kind: 'python.opaque', targetKey: '', target: '', because: 'No youth data goes to outside "AI" or analysis code' },
    { effect: 'forbid', data: '*', kind: 'output.stderr', targetKey: '', target: '', because: 'Nothing we hold lands in error logs.' },
  ],
};

test('the terms form writes terms.toml that validates and explains back what was entered', () => {
  const checked = checkForm(modules, artifact, FORM);
  assert.equal(checked.ok, true, JSON.stringify(checked));
  assert.deepEqual(checked.problems, []);
  assert.equal(call(modules, artifact, 'validate', [checked.toml]).text, '{"ok":true}');
  const sentences = checked.explain.split('\n');
  for (const expected of [
    'Terms from Riverside Youth League, version 2: How participant records may be used.',
    'Youth records may be sent over the web to records.example.org, because The system of record we chose.',
    'Youth records may not go to Python or outside analysis code, because No youth data goes to outside "AI" or analysis code.',
    'Any data may not go to error output or logs, because Nothing we hold lands in error logs.',
  ]) assert.ok(sentences.includes(expected), `${expected}\n---\n${checked.explain}`);
  assert.doesNotMatch(checked.explain, /network\.http|python\.opaque|output\.stderr/);
});

test('a problem in the form is shown beside the row that caused it', () => {
  const form = structuredClone(FORM);
  form.rules[1].because = '';
  form.rules[2].data = 'Youth Records';
  const checked = checkForm(modules, artifact, form);
  assert.equal(checked.ok, true);
  const byRow = checked.problems.map((problem) => [problem.row, problem.code]).sort();
  assert.deepEqual(byRow, [[1, 'E_TERMS_MISSING_BECAUSE'], [2, 'E_TERMS_FORMAT']]);
  for (const problem of checked.problems) assert.doesNotMatch(problem.message, /^line \d+/);
  const header = checkForm(modules, artifact, { ...FORM, version: 'two' });
  assert.deepEqual(header.problems.map((problem) => problem.row), [-1]);
});

test('the form offers exactly the kinds the checker knows, with plain names', async () => {
  const page = await readFile(path.join(SITE_ROOT, 'public', 'terms', 'index.html'), 'utf8');
  const options = [...page.matchAll(/<option value="([a-z.]+)" data-target="([a-z]*)">([^<]+)<\/option>/g)];
  const kinds = JSON.parse(call(modules, artifact, 'effect_kinds', []).text);
  assert.deepEqual(options.map((match) => match[1]), kinds);
  for (const [, kind, , name] of options) assert.ok(!name.includes(kind), name);
  assert.equal(termsToml({ owner: 'x', version: '1', rules: [] }).text, '[terms]\nformat = 1\nowner = "x"\nversion = 1\n');
});

test('a result is shown with the terms in plain sentences', async () => {
  const outcome = evaluate(modules, artifact, { mode: 'surface', terms: await fixture('youth_terms.toml'), surface: await fixture('surface_declared.json') });
  assert.match(outcome.explain, /Youth records may be sent over the web to records\.example\.org/);
});

test('checking issues no network request', () => {
  assert.deepEqual(requests, []);
});

test('the page script requests only its own two assets', async () => {
  const source = await readFile(path.join(SITE_ROOT, 'src', 'playground', 'terms.mjs'), 'utf8');
  for (const api of ['XMLHttpRequest', 'WebSocket', 'EventSource', 'sendBeacon', 'navigator.', 'import(']) {
    assert.ok(!source.includes(api), api);
  }
  assert.equal([...source.matchAll(/\bfetch\(/g)].length, 1, 'one fetch, inside fetchBytes');
  const fetched = [...source.matchAll(/fetchBytes\('([^']+)'\)/g)].map((match) => match[1]).sort();
  assert.deepEqual(fetched, ['guion_vm.wasm', 'terms.gub']);
});

test('the built page runs only its own module and is linked from the main page', async () => {
  const page = await readFile(path.join(SITE_ROOT, 'public', 'terms', 'index.html'), 'utf8');
  assert.deepEqual([...page.matchAll(/<script[^>]*>/g)].map((match) => match[0]), ['<script type="module" src="../playground/terms.mjs">']);
  assert.doesNotMatch(page, /(?:href|src)="(?:https?:)?\/\//);
  assert.ok(page.includes('Signed results come from <code>guion terms check --sign</code>'));
  const main = await readFile(path.join(SITE_ROOT, 'public', 'index.html'), 'utf8');
  assert.ok(main.includes('href="terms/"'));
});

// Invariant: one checker. The command line and the browser give the same result JSON.
test('the browser and guion terms check give byte-identical results', { skip: !existsSync(binary) && 'no release binary at target/release/guion' }, async () => {
  const cases = [
    { args: ['--terms', path.join(FIXTURES, 'youth_terms.toml'), '--surface', path.join(FIXTURES, 'surface_declared.json')], input: { mode: 'surface', terms: await fixture('youth_terms.toml'), surface: await fixture('surface_declared.json') } },
    { args: ['--terms', path.join(FIXTURES, 'youth_terms_systems.toml'), '--cutter', path.join(FIXTURES, 'cutter_catalog.json'), '--system', 'records_app'], input: { mode: 'cutter', terms: await fixture('youth_terms_systems.toml'), catalog: await fixture('cutter_catalog.json'), system: 'records_app' } },
  ];
  for (const { args, input } of cases) {
    let cli;
    try {
      cli = execFileSync(binary, ['terms', 'check', '--json', ...args], { encoding: 'utf8' });
    } catch (error) {
      cli = error.stdout; // exit 1 when something is forbidden or not covered
    }
    const browser = evaluate(modules, artifact, input);
    assert.equal(browser.json, cli.trim(), input.mode);
  }
});
