'use strict';
const $ = id => document.getElementById(id);
const store = {
  get(k) { try { return localStorage.getItem(k); } catch { return null; } },
  set(k, v) { try { v == null ? localStorage.removeItem(k) : localStorage.setItem(k, v); } catch {} }
};

// Trong app Tauri: gọi thẳng lệnh Rust. Trên trình duyệt: gọi bộ trung tâm (hub/) qua HTTP.
const native = window.__TAURI__?.core.invoke;
async function call(command, args = {}) {
  if (native) return native(command, args);
  let res;
  try {
    res = await fetch(`/api/${command}`, {
      method: 'POST', body: JSON.stringify(args),
      headers: { 'Content-Type': 'application/json', 'X-Token': store.get('token') || '' }
    });
  } catch { throw 'Không kết nối được bộ trung tâm. Kiểm tra Wi-Fi và máy đang chạy.'; }
  const body = await res.json().catch(() => ({ error: 'Bộ trung tâm gặp lỗi.' }));
  if (res.status === 401) { store.set('token', null); show('login'); throw body.error; }
  if (!res.ok) throw body.error;
  return body;
}

let tvs = [], current = store.get('tv'), appsFor = null, seq = 0;

function toast(msg, ms = 3500) {
  $('toast').textContent = msg; $('toast').classList.add('show');
  clearTimeout(toast.t); toast.t = setTimeout(() => $('toast').classList.remove('show'), ms);
}
function show(id) { for (const s of ['login', 'empty', 'remote']) $(s).hidden = s !== id; }

// Hộp thoại: trả về chuỗi đã nhập, true (không có ô nhập), hoặc null khi hủy
function ask(text, yes, value) {
  const d = $('ask'), input = $('askinput'), hasInput = value !== undefined;
  $('asktext').textContent = text; $('askyes').textContent = yes;
  input.hidden = !hasInput; input.value = value || '';
  d.returnValue = '';
  d.showModal();
  if (hasInput) input.select(); else $('askno').focus();
  return new Promise(done => {
    d.onclose = () => done(d.returnValue !== 'ok' ? null : hasInput ? input.value : true);
  });
}
$('askno').onclick = () => $('ask').close('');

const tv = () => tvs.find(t => t.id === current);

$('loginform').onsubmit = async e => {
  e.preventDefault();
  if (await run(async () => store.set('token', await call('login', { pin: $('pin').value })))) {
    $('pin').value = ''; $('pin').blur(); refresh();
  }
};

function render() {
  if (!tvs.length) return show('empty');
  if (!tv()) current = tvs[0].id;
  const t = tv();
  show('remote');
  const tabs = $('tabs');
  tabs.hidden = tvs.length < 2;
  tabs.replaceChildren(...tvs.map(x => {
    const b = document.createElement('button');
    b.textContent = x.name; b.setAttribute('aria-pressed', x.id === current);
    b.onclick = () => {
      current = x.id; store.set('tv', x.id);
      const left = b.offsetLeft - (tabs.clientWidth - b.offsetWidth) / 2; // đưa tivi đang chọn vào giữa
      render(); tabs.scrollLeft = left;
    };
    return b;
  }));
  $('name').textContent = t.name;
  $('state').textContent = !t.online ? 'Không trả lời' : t.power === 'on' ? 'Đang bật'
    : t.power ? 'Đang chờ' : 'Đã kết nối';
  $('state').classList.toggle('on', t.online && t.power !== 'standby');
  document.querySelectorAll('[data-key]').forEach(b => {
    b.hidden = !t.keys.includes(b.dataset.key);
  });
  document.querySelectorAll('.rocker, .mid').forEach(g => {
    g.hidden = !g.querySelector('[data-key]:not([hidden])');
  });
  if (t.online && appsFor !== t.id) loadApps();
  if (!t.online && appsFor !== t.id) appsNote('Danh sách hiện khi tivi trả lời.');
}
function appsNote(text) {
  const p = document.createElement('p'); p.textContent = text; $('apps').replaceChildren(p);
}

async function refresh() {
  if (document.hidden) return;
  if (!native && !store.get('token')) return show('login');
  const n = ++seq;
  try {
    const list = await call('list');
    if (n === seq) { tvs = list; render(); }
  } catch (e) { toast(e); }
}

async function loadApps() {
  const id = current;
  appsFor = id; appsNote('Đang tải…');
  try {
    const list = await call('apps', { id });
    if (id !== current) return;
    if (!list.length) return appsNote('Tivi không trả về ứng dụng nào.');
    $('apps').replaceChildren(...list.map(a => {
      const b = document.createElement('button');
      b.textContent = a.name;
      b.onclick = () => run(() => call('launch', { id, app: a.id }), `Đang mở ${a.name}`);
      return b;
    }));
  } catch (e) { if (id === current) appsNote(e); }
}
$('loadapps').onclick = loadApps;

async function run(fn, ok) {
  try { const r = await fn(); if (ok) toast(typeof ok === 'function' ? ok(r) : ok); return true; }
  catch (e) { toast(String(e)); return false; }
}

// Gửi lần lượt từng phím; giữ phím thì lặp, nhưng không dồn lệnh khi tivi chậm
let chain = Promise.resolve(), waiting = 0;
function press(key) {
  if (waiting >= 4) return Promise.resolve(false);
  const id = current; waiting++;
  if (navigator.vibrate) navigator.vibrate(12);
  if (!tv().paired) toast('Chọn Cho phép trên màn hình tivi', 30000);
  const job = chain.then(() => run(async () => {
    await call('key', { id, key });
    const t = tvs.find(x => x.id === id);
    if (t && !t.paired) { t.paired = true; toast('Đã ghép nối với tivi'); appsFor = null; refresh(); }
  })).finally(() => waiting--);
  chain = job;
  return job;
}
document.querySelectorAll('[data-key]').forEach(b => {
  let held = false, byPointer = false;
  const stop = () => { held = false; b.classList.remove('held'); };
  b.addEventListener('pointerdown', async e => {
    if (e.button) return;
    byPointer = true; held = true; b.classList.add('held');
    try { b.setPointerCapture(e.pointerId); } catch {}
    let ok = await press(b.dataset.key);
    if (!('repeat' in b.dataset)) return;
    await new Promise(r => setTimeout(r, 380));
    while (held && ok) {
      ok = await press(b.dataset.key);
      await new Promise(r => setTimeout(r, 110));
    }
  });
  for (const ev of ['pointerup', 'pointercancel', 'lostpointercapture']) b.addEventListener(ev, stop);
  // Bàn phím và trình đọc màn hình chỉ tạo sự kiện click
  b.addEventListener('click', () => { if (byPointer) byPointer = false; else press(b.dataset.key); });
  b.addEventListener('contextmenu', e => e.preventDefault());
});

$('power').onclick = async () => {
  const t = tv();
  if (t.online && t.power !== 'standby' && !await ask(`Tắt ${t.name}?`, 'Tắt')) return;
  await run(() => call('power', { id: t.id }), r => r);
  setTimeout(refresh, 2500);
};

const foundText = r => r.added ? `Đã thêm ${r.added} tivi` : r.moved ? 'Đã cập nhật địa chỉ tivi'
  : r.found ? 'Không có tivi mới' : 'Không thấy tivi nào. Kiểm tra tivi đã bật và cùng Wi-Fi.';
const acts = {
  async scan(btn) {
    btn.disabled = true; toast('Đang tìm tivi trong mạng…', 30000);
    await run(() => call('scan'), foundText);
    btn.disabled = false; appsFor = null; refresh();
  },
  async addip() {
    const ip = await ask('Địa chỉ IP của tivi, ví dụ 192.168.1.20', 'Thêm', '');
    if (ip === null) return;
    toast('Đang kiểm tra địa chỉ…', 30000);
    await run(() => call('add_ip', { ip }), foundText);
    appsFor = null; refresh();
  },
  async rename() {
    const id = current, name = await ask('Tên tivi', 'Lưu', tv().name);
    if (name !== null && await run(() => call('rename', { id, name }), 'Đã đổi tên')) refresh();
  },
  async remove() {
    const id = current;
    if (await ask(`Gỡ ${tv().name}? Muốn dùng lại phải tìm và ghép nối lại.`, 'Gỡ')
        && await run(() => call('remove', { id }), 'Đã gỡ tivi')) refresh();
  }
};
document.querySelectorAll('[data-act]').forEach(b => b.onclick = () => acts[b.dataset.act](b));

// Mở lại app: bỏ kết nối cũ vì có thể đã đứt trong lúc điện thoại ngủ
document.addEventListener('visibilitychange', async () => {
  if (document.hidden) return;
  if (native) await call('reset');
  refresh();
});
setInterval(refresh, 6000);
refresh();
