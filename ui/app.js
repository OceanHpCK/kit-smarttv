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

let tvs = [], current = store.get('tv'), appsFor = null, inputsFor = null, guardView = null, guardFor = null, lastQuizKey = '', seq = 0;
const SUBJ = { math: 'Toán', vietnamese: 'Tiếng Việt', english: 'Tiếng Anh', mixed: 'Tổng hợp' };
const fmtTime = s => {
  s = Math.max(0, Math.floor(s || 0));
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), sec = s % 60;
  const mm = String(m).padStart(2, '0'), ss = String(sec).padStart(2, '0');
  return h ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
};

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
  document.querySelectorAll('.rocker, .mid, .media').forEach(g => {
    g.hidden = !g.querySelector('[data-key]:not([hidden])');
  });
  $('inputsbox').hidden = !t.has_inputs;
  $('textbtn').hidden = !t.has_text;
  $('pinbtn').hidden = Boolean(native);
  $('logoutbtn').hidden = Boolean(native);
  if (t.online && appsFor !== t.id) loadApps();
  if (!t.online && appsFor !== t.id) appsNote('Danh sách hiện khi tivi trả lời.');
  if (t.has_inputs && t.online && inputsFor !== t.id) loadInputs();
  if (t.has_inputs && !t.online && inputsFor !== t.id) inputsNote('Danh sách hiện khi tivi trả lời.');
  $('guardbar').hidden = Boolean(native);
  if (!native && guardFor !== t.id) loadGuard();
  renderGuard();
}
function appsNote(text) {
  const p = document.createElement('p'); p.textContent = text; $('apps').replaceChildren(p);
}
function inputsNote(text) {
  const p = document.createElement('p'); p.textContent = text; $('inputs').replaceChildren(p);
}

async function refresh() {
  if (document.hidden) return;
  if (!native && !store.get('token')) return show('login');
  const n = ++seq;
  try {
    const list = await call('list');
    if (n === seq) { tvs = list; render(); if (!native && current) loadGuard(); }
  } catch (e) { toast(e); }
}

async function loadGuard() {
  if (native || !current || !store.get('token')) return;
  const id = current;
  guardFor = id;
  try {
    const v = await call('guard_get', { id });
    if (id === current) { guardView = v; renderGuard(); }
  } catch {}
}

function renderGuard() {
  const locked = guardView?.state?.phase === 'locked';
  const quizzing = guardView?.state?.phase === 'quiz_pending';
  const watching = guardView?.state?.phase === 'watching';
  $('lockcard').hidden = !locked;
  $('quizcard').hidden = !quizzing;
  document.body.style.overflow = (locked || quizzing) ? 'hidden' : '';
  if (!guardView) return;
  const { config: c, state: st } = guardView;
  $('gquiznow').hidden = !c.quiz_enabled || locked || quizzing;
  if (watching) {
    lastQuizKey = '';
    $('gstatus').textContent = `Còn ${fmtTime(st.remaining_secs)}`;
    $('gsub').textContent = st.next_quiz_secs != null
      ? `Bài tập ${SUBJ[c.subject] || ''} Lớp ${c.grade} sau ${fmtTime(st.next_quiz_secs)}`
      : `Hết giờ sẽ khóa ${c.lock_mins} phút`;
    $('gbtn').textContent = 'Dừng';
    $('gbtn').classList.remove('gstart');
  } else if (locked) {
    lastQuizKey = '';
    $('gstatus').textContent = `Đang khóa · ${fmtTime(st.remaining_secs)}`;
    $('gsub').textContent = st.reason || 'Hết giờ xem';
    $('gbtn').textContent = 'Mở khóa';
    $('gbtn').classList.remove('gstart');
    $('lockmsg').textContent = st.message || c.message;
    $('lockclock').textContent = fmtTime(st.remaining_secs);
    $('lockreason').textContent = st.resume_quiz
      ? `${st.reason} · Hết giờ phạt sẽ làm câu hỏi mới`
      : st.reason;
  } else if (quizzing) {
    const q = st.question;
    $('gstatus').textContent = 'Chờ giải bài tập';
    $('gsub').textContent = `${SUBJ[q.subject] || ''} · Lớp ${q.grade}`;
    $('gbtn').textContent = 'Mở khóa';
    $('gbtn').classList.remove('gstart');
    $('quizmeta').textContent = `Bài tập ${SUBJ[q.subject] || ''} · Lớp ${q.grade}`;
    $('quizprompt').textContent = q.prompt;
    const key = `${q.subject}|${q.grade}|${q.prompt}|${q.options.join('|')}`;
    if (key !== lastQuizKey) {
      lastQuizKey = key;
      $('quizopts').replaceChildren(...q.options.map((opt, idx) => {
        const b = document.createElement('button');
        b.textContent = opt;
        b.onclick = () => answerQuiz(idx);
        return b;
      }));
    }
  } else {
    lastQuizKey = '';
    $('gstatus').textContent = `Hẹn giờ: xem ${c.watch_mins}p · khóa ${c.lock_mins}p`;
    $('gsub').textContent = c.quiz_enabled
      ? `Hỏi ${SUBJ[c.subject] || ''} Lớp ${c.grade} mỗi ${c.quiz_interval_mins}p (sai +${c.quiz_penalty_mins}p)`
      : 'Chưa bật hẹn giờ';
    $('gbtn').textContent = 'Bắt đầu';
    $('gbtn').classList.add('gstart');
  }
}

async function unlockGuard() {
  const pin = await ask('Nhập mã PIN 6 số của phụ huynh để mở khóa / dừng hẹn giờ', 'Xác nhận', '');
  if (!pin) return;
  await run(async () => {
    guardView = await call('guard_stop', { id: current, pin });
    renderGuard();
  }, 'Đã mở khóa & dừng hẹn giờ');
}

async function answerQuiz(choice) {
  await run(async () => {
    const res = await call('guard_answer', { id: current, choice });
    guardView = res.view;
    renderGuard();
    toast(res.correct ? 'Chính xác! Chúc bé xem tiếp vui vẻ!' : `Chưa đúng (Đáp án: ${res.expected}). Bị khóa thêm thời gian!`, 4500);
  });
}

$('gbtn').onclick = async () => {
  if (!guardView || guardView.state.phase === 'idle') {
    await run(async () => {
      guardView = await call('guard_start', { id: current });
      renderGuard();
    }, 'Đã bắt đầu đếm giờ xem TV');
  } else {
    unlockGuard();
  }
};
$('gquiznow').onclick = async () => {
  await run(async () => {
    guardView = await call('guard_quiz_now', { id: current });
    renderGuard();
  });
};
$('lockunlock').onclick = unlockGuard;
$('quizunlock').onclick = unlockGuard;

$('gquiz').onchange = () => { $('gquizbox').hidden = !$('gquiz').checked; };
$('gcancel').onclick = () => $('guarddlg').close('');
$('gcfg').onclick = () => {
  const c = guardView?.config || {
    watch_mins: 15, lock_mins: 15, message: 'Hết giờ xem tivi rồi! Hãy nghỉ ngơi nhé.',
    enforce_mode: 'tv_screen', quiz_enabled: false, quiz_interval_mins: 5,
    quiz_penalty_mins: 1, grade: 1, subject: 'math'
  };
  $('gwatch').value = c.watch_mins;
  $('glock').value = c.lock_mins;
  $('gmsg').value = c.message;
  $('gmode').value = c.enforce_mode;
  $('gquiz').checked = Boolean(c.quiz_enabled);
  $('gint').value = c.quiz_interval_mins;
  $('gpen').value = c.quiz_penalty_mins;
  $('ggrade').value = String(c.grade);
  $('gsubj').value = c.subject;
  $('gquizbox').hidden = !$('gquiz').checked;
  $('guarddlg').showModal();
};
$('guardform').onsubmit = async e => {
  e.preventDefault();
  const config = {
    watch_mins: Number($('gwatch').value) || 15,
    lock_mins: Number($('glock').value) || 15,
    message: $('gmsg').value.trim(),
    enforce_mode: $('gmode').value,
    quiz_enabled: $('gquiz').checked,
    quiz_interval_mins: Number($('gint').value) || 5,
    quiz_penalty_mins: Number($('gpen').value) || 1,
    grade: Number($('ggrade').value) || 1,
    subject: $('gsubj').value
  };
  $('guarddlg').close('ok');
  await run(async () => {
    guardView = await call('guard_set', { id: current, config });
    renderGuard();
  }, 'Đã lưu cài đặt hẹn giờ');
};

setInterval(() => {
  if (!guardView || document.hidden) return;
  const st = guardView.state;
  if (st.phase === 'watching') {
    if (st.remaining_secs > 0) st.remaining_secs--;
    if (st.next_quiz_secs != null && st.next_quiz_secs > 0) st.next_quiz_secs--;
    renderGuard();
    if (st.remaining_secs === 0 || st.next_quiz_secs === 0) loadGuard();
  } else if (st.phase === 'locked') {
    if (st.remaining_secs > 0) st.remaining_secs--;
    renderGuard();
    if (st.remaining_secs === 0) loadGuard();
  }
}, 1000);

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

async function loadInputs() {
  const id = current;
  inputsFor = id; inputsNote('Đang tải…');
  try {
    const list = await call('inputs', { id });
    if (id !== current) return;
    if (!list.length) return inputsNote('Không thấy nguồn vào nào.');
    $('inputs').replaceChildren(...list.map(inp => {
      const b = document.createElement('button');
      b.textContent = inp.name;
      b.onclick = () => run(() => call('switch_input', { id, input: inp.id }), `Đang chuyển sang ${inp.name}`);
      return b;
    }));
  } catch (e) { if (id === current) inputsNote(e); }
}
$('loadinputs').onclick = loadInputs;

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
    if (t && !t.paired) { t.paired = true; toast('Đã ghép nối với tivi'); appsFor = null; inputsFor = null; refresh(); }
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
    btn.disabled = false; appsFor = null; inputsFor = null; refresh();
  },
  async addip() {
    const ip = await ask('Địa chỉ IP của tivi, ví dụ 192.168.1.20', 'Thêm', '');
    if (ip === null) return;
    toast('Đang kiểm tra địa chỉ…', 30000);
    await run(() => call('add_ip', { ip }), foundText);
    appsFor = null; inputsFor = null; refresh();
  },
  async addapp() {
    const id = current;
    const app = await ask('Mã ứng dụng (ví dụ: 3201606009684)', 'Tiếp', '');
    if (!app || !app.trim()) return;
    const name = await ask('Tên hiển thị', 'Lưu', '');
    if (name !== null && await run(() => call('add_app', { id, app, name }), 'Đã thêm ứng dụng')) {
      appsFor = null; loadApps();
    }
  },
  async sendtext() {
    const id = current;
    const text = await ask('Nhập chữ gửi lên tivi', 'Gửi', '');
    if (text) await run(() => call('send_text', { id, text }), 'Đã gửi chữ');
  },
  async rename() {
    const id = current, name = await ask('Tên tivi', 'Lưu', tv().name);
    if (name !== null && await run(() => call('rename', { id, name }), 'Đã đổi tên')) refresh();
  },
  async remove() {
    const id = current;
    if (await ask(`Gỡ ${tv().name}? Muốn dùng lại phải tìm và ghép nối lại.`, 'Gỡ')
        && await run(() => call('remove', { id }), 'Đã gỡ tivi')) refresh();
  },
  async changepin() {
    const pin = await ask('Nhập mã PIN 6 số hiện tại', 'Tiếp', '');
    if (!pin) return;
    const new_pin = await ask('Nhập mã PIN mới (6 số, để trống để tự tạo ngẫu nhiên)', 'Đổi PIN', '');
    if (new_pin === null) return;
    await run(() => call('change_pin', { pin, new_pin }), p => `Đã đổi mã PIN mới: ${p} (các máy khác đã đăng xuất)`);
  },
  async logout() {
    if (!await ask('Đăng xuất thiết bị này khỏi bộ trung tâm?', 'Đăng xuất')) return;
    try { await call('logout'); } catch {}
    store.set('token', null);
    tvs = []; appsFor = null; inputsFor = null;
    show('login');
  }
};
document.querySelectorAll('[data-act]').forEach(b => b.onclick = () => acts[b.dataset.act](b));

// Mở lại app: bỏ kết nối cũ vì có thể đã đứt trong lúc điện thoại ngủ
document.addEventListener('visibilitychange', async () => {
  if (document.hidden) return;
  if (native || store.get('token')) {
    try { await call('reset'); } catch {}
  }
  refresh();
});
setInterval(refresh, 6000);
refresh();
