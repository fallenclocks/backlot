// Run with node --test crates/backlot-cli/src/studio_prop_tracks.test.cjs
const test = require('node:test');
const assert = require('node:assert/strict');
const History = require('./studio_prop_tracks.js');
const study = require('../../backlot-stage/src/prop_tracks/handoff_study.json');

function storage() {
  const values = new Map();
  return {
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
    first: () => values.values().next().value
  };
}

test('one batch is one undo and a no-op keeps redo', () => {
  const draft = new History();
  draft.open(study);
  const changed = structuredClone(study);
  Object.assign(changed.contacts[2], {start: 65, end: 161, fade_in: 4, mode: 'shared'});
  assert.ok(draft.commit(changed));
  assert.ok(draft.move('undo'));
  assert.deepEqual(draft.track, study);
  assert.equal(draft.move('undo'), false);
  assert.equal(draft.commit(structuredClone(study)), false);
  assert.ok(draft.move('redo'));
  assert.deepEqual(draft.track, changed);
});

test('failed autosave keeps history and dirty track until retry, then restores same tick', () => {
  const store = storage();
  const draft = new History();
  draft.open(study);
  draft.save(store, 60);
  const original = store.first();
  const next = structuredClone(study);
  next.contacts[0].end = 70;
  draft.commit(next);
  const later = structuredClone(next);
  later.contacts[0].end = 68;
  draft.commit(later);
  draft.move('undo');
  const blocked = {...store, setItem() { throw new Error('quota'); }};
  assert.throws(() => draft.save(blocked, 71), /quota/);
  assert.equal(store.first(), original);
  assert.equal(draft.dirty, true);
  assert.throws(() => draft.open({...study, pack_id: 'other'}), /before switching/);
  assert.deepEqual(draft.track, next);
  assert.equal(draft.undo.length, 1);
  assert.equal(draft.redo.length, 1);
  draft.save(store, 71);
  assert.deepEqual(JSON.parse(store.first()), {track: next, tick: 71});
  assert.equal(draft.dirty, false);
  draft.open({...study, pack_id:'other'});
  assert.equal(draft.undo.length + draft.redo.length, 0);
});

test('opening original JSON or a stale tab cannot silently overwrite a browser override', () => {
  const store = storage();
  const first = new History();
  first.open(study);
  first.save(store, 60);
  const second = new History();
  second.open(study);
  assert.throws(() => second.save(store, 61), /already exists/);
  second.open(JSON.parse(store.first()).track, store.first());
  second.save(store, 62);
  assert.throws(() => first.save(store, 63), /already exists/);
  assert.equal(JSON.parse(store.first()).tick, 62);
});
