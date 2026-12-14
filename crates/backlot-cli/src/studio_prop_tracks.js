// This editor has no pack-file or game write route. Director polling is independent.
(() => {
  'use strict';
  const prefix = 'backlot.prop.v1:';
  const keyFor = t => prefix + JSON.stringify([t.pack_id, t.scene_id, t.prop_id]);
  class History {
    constructor() {
      this.undo = [];
      this.redo = [];
      this.dirty = false;
    }
    open(track, revision = null) {
      if (this.dirty) throw new Error('Save this draft before switching tracks.');
      this.track = track;
      this.revision = revision;
      this.undo.length = this.redo.length = 0;
    }
    commit(next) {
      if (keyFor(next) !== keyFor(this.track)) throw new Error('Track identity changed.');
      if (JSON.stringify(next) === JSON.stringify(this.track)) return false;
      this.undo.push(this.track);
      if (this.undo.length > 64) this.undo.shift();
      this.redo.length = 0;
      this.track = next;
      this.dirty = true;
      return true;
    }
    move(direction) {
      const source = this[direction];
      if (!source.length) return false;
      this[direction === 'undo' ? 'redo' : 'undo'].push(this.track);
      this.track = source.pop();
      this.dirty = true;
      return true;
    }
    save(storage, tick) {
      const key = keyFor(this.track);
      if (storage.getItem(key) !== this.revision) {
        throw new Error('A different override already exists. Download or restore it before editing.');
      }
      const revision = JSON.stringify({ track: this.track, tick });
      storage.setItem(key, revision);
      this.revision = revision;
      this.dirty = false;
    }
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = History;
    return;
  }

  const el = name => document.getElementById('pt-' + name);
  const draft = new History();
  const fields = ['start', 'end', 'fade_in', 'fade_out'];
  const report = message => { el('error').textContent = message; };
  let selected = 0, tick = 0, sample, pending = false, busy = false, download, savedMessage;
  let request = 0, timer;
  const locked = () => pending || busy || draft.dirty;
  window.addEventListener('beforeunload', event => {
    if (locked()) {
      event.preventDefault();
      event.returnValue = true;
    }
  });
  function controls() {
    const blocked = busy || pending;
    el('undo').disabled = blocked || !draft.undo.length;
    el('redo').disabled = blocked || !draft.redo.length;
    el('retry').disabled = blocked || !draft.dirty;
    el('export').disabled = blocked || !draft.track;
    el('confirm').hidden = blocked || !download || download !== draft.track || !draft.dirty;
    for (const id of ['study', 'open', 'restore', 'drafts']) {
      el(id).disabled = locked() || (id === 'restore' && !el('drafts').value);
    }
    for (const input of el('form').elements) input.disabled = busy;
    for (const id of ['tick', 'scrub']) el(id).disabled = busy;
    el('save').classList.toggle('dirty', draft.dirty || pending);
    if (pending) el('save').textContent = 'Apply or reset the pending window before switching.';
    else if (draft.dirty) el('save').textContent = 'Unsaved override. Retry or download before switching.';
    else el('save').textContent = savedMessage || '';
  }
  function listSaved() {
    const select = el('drafts');
    select.replaceChildren();
    try {
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i);
        if (!key?.startsWith(prefix)) continue;
        const label = JSON.parse(key.slice(prefix.length)).join(' / ');
        select.add(new Option(label, key));
      }
      if (draft.track) select.value = keyFor(draft.track);
      if (select.selectedIndex < 0) select.selectedIndex = 0;
    } catch (error) {
      report('Browser storage unavailable. Download edits as JSON. ' + error.message);
    }
    if (!select.options.length) select.add(new Option('No browser overrides', ''));
  }
  function persist() {
    download = null;
    report('');
    try {
      draft.save(localStorage, tick);
      savedMessage = 'Override saved in this browser at tick ' + tick;
      listSaved();
    } catch (error) {
      report('Autosave failed. ' + error.message);
    }
    controls();
  }
  function readFields() {
    const c = draft.track.contacts[selected];
    for (const field of fields) el(field).value = c[field];
    el('mode').value = c.mode;
    pending = false;
    controls();
  }
  function numbers(values) {
    return values.map(x => x.toFixed(4)).join('  ');
  }
  function draw() {
    const t = draft.track;
    const start = t.keys[0].tick, end = t.keys.at(-1).tick;
    const percent = n => 100 * n / (end - start + 1) + '%';
    el('editor').hidden = false;
    el('identity').textContent = [t.pack_id, t.scene_id, t.prop_id].join(' / ');
    for (const name of ['tick','scrub']) {
      const input = el(name);
      input.min = start;
      input.max = end;
      input.value = tick;
    }
    el('time').textContent = 'of ' + end + ' · ' + t.fps + ' fps';
    el('world').textContent = 'World XYZ (m)  ' + numbers(sample.world.position) +
      '  ·  XYZW  ' + numbers(sample.world.rotation);
    const rail = el('rail');
    rail.replaceChildren();
    const order = ['giver','receiver','support'];
    const indices = t.contacts.map((_,i) => i).sort((a,b) =>
      order.indexOf(t.contacts[a].kind) - order.indexOf(t.contacts[b].kind) ||
      t.contacts[a].start - t.contacts[b].start);
    for (const i of indices) {
      const c = t.contacts[i], target = sample.contacts[i];
      const row = document.createElement('button');
      row.type = 'button';
      row.classList.toggle('active', i === selected);
      row.setAttribute('aria-pressed', String(i === selected));
      const label = document.createElement('span');
      label.textContent = c.id;
      const caption = document.createElement('small');
      caption.textContent = c.kind + ' · ' + c.start + '–' + c.end;
      label.append(document.createElement('br'), caption);
      const lane = document.createElement('span');
      lane.className = 'lane';
      lane.style.setProperty('--rail', ['var(--cyan)','var(--accent)','var(--ok)'][order.indexOf(c.kind)]);
      function bar(from, count, opacity) {
        const b = document.createElement('i');
        b.style.left = percent(from - start);
        b.style.width = percent(count);
        b.style.opacity = opacity;
        lane.append(b);
      }
      bar(c.start - c.fade_in, c.fade_in + c.end - c.start + 1 + c.fade_out, 0.28);
      bar(c.start, c.end - c.start + 1, 1);
      const cursor = document.createElement('i');
      cursor.className = 'cursor';
      cursor.style.left = percent(tick - start + 0.5);
      lane.append(cursor);
      row.append(label, lane, target.active ? 'Held' : Math.round(target.weight * 100) + '%');
      row.onclick = () => {
        if (busy || pending) return;
        selected = i;
        readFields();
        draw();
      };
      rail.append(row);
    }
    const contact = sample.contacts[selected];
    el('target').textContent = contact.id + ' · target XYZ (m)  ' + numbers(contact.target_m);
  }
  function preview(track, at) {
    return fetchJson('/api/prop-sample', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({track, tick: at})
    });
  }
  async function action(callback) {
    if (busy) return;
    busy = true;
    clearTimeout(timer);
    request++;
    controls();
    report('');
    try { await callback(); }
    catch (error) { report(error.message); }
    finally {
      busy = false;
      controls();
      if (draft.track) el('scrub').value = el('tick').value = tick;
    }
  }
  function openTrack(load) {
    if (locked()) return;
    action(async () => {
      const {track, tick: savedTick, revision} = await load();
      const at = savedTick ?? track.keys[0].tick;
      const result = await preview(track, at);
      draft.open(track, revision);
      savedMessage = revision ? 'Restored browser override at tick ' + at : 'Original track · no edits';
      tick = at;
      sample = result;
      selected = 0;
      download = null;
      readFields();
      draw();
    });
  }
  function scrub(at) {
    if (busy) return;
    const id = ++request;
    clearTimeout(timer);
    timer = setTimeout(async () => {
      try {
        const next = await preview(draft.track, at);
        if (request !== id) return;
        sample = next;
        tick = at;
        draw();
      } catch (error) {
        if (request !== id) return;
        el('tick').value = el('scrub').value = tick;
        report(error.message);
      }
    }, 45);
  }
  el('scrub').oninput = event => scrub(event.target.valueAsNumber);
  el('tick').onchange = event => scrub(event.target.valueAsNumber);
  el('form').oninput = () => { pending = true; controls(); };
  el('reset').onclick = () => { report(''); readFields(); };
  el('form').onsubmit = event => {
    event.preventDefault();
    action(async () => {
      const next = structuredClone(draft.track);
      const c = next.contacts[selected];
      for (const field of fields) c[field] = el(field).valueAsNumber;
      c.mode = el('mode').value;
      const result = await preview(next, tick);
      pending = false;
      sample = result;
      if (draft.commit(next)) persist();
      draw();
    });
  };
  for (const direction of ['undo','redo']) {
    el(direction).onclick = () => action(async () => {
      const next = draft[direction].at(-1);
      if (!next) return;
      sample = await preview(next, tick);
      draft.move(direction);
      persist();
      readFields();
      draw();
    });
  }
  el('retry').onclick = persist;
  el('study').onclick = () => openTrack(async () => ({
    track: await fetchJson('/api/prop-study'), tick: 60
  }));
  el('restore').onclick = () => openTrack(() => {
    const key = el('drafts').value;
    const revision = localStorage.getItem(key);
    const saved = JSON.parse(revision);
    if (!saved || keyFor(saved.track) !== key) throw new Error('Invalid saved track identity.');
    return { track: saved.track, tick: saved.tick, revision };
  });
  el('open').onclick = () => el('file').click();
  el('file').onchange = event => {
    const file = event.target.files[0];
    event.target.value = '';
    if (!file) return;
    openTrack(async () => {
      if (file.size > 1024 * 1024) throw new Error('Open a track JSON file under 1 MiB.');
      return { track: JSON.parse(await file.text()) };
    });
  };
  el('export').onclick = () => {
    const url = URL.createObjectURL(new Blob([JSON.stringify(draft.track, null, 2)], {type:'application/json'}));
    const link = document.createElement('a');
    link.download = 'prop-override.json';
    link.href = url;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 30000);
    download = draft.track;
    controls();
  };
  el('confirm').onclick = () => {
    if (download !== draft.track || pending || busy) return;
    draft.dirty = false;
    savedMessage = 'Saved by download. Browser override unchanged.';
    report('');
    controls();
  };
  listSaved();
  controls();
  if (el('drafts').value) el('restore').click();
  else el('study').click();
})();
