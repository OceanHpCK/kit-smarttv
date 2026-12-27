'use strict';
const $ = id => document.getElementById(id);
const store = {
  get(k) { try { return localStorage.getItem(k); } catch { return null; } },
  set(k, v) { try { v == null ? localStorage.removeItem(k) : localStorage.setItem(k, v); } catch {} }
};

// Theme sáng / tối
function applyTheme(t) {
  document.documentElement.setAttribute('data-theme', t);
  $('themebtn').textContent = t === 'light' ? '🌙' : '☀️';
  $('metaTheme').content = t === 'light' ? '#f1f5f9' : '#11151d';
  store.set('theme', t);
}
applyTheme(store.get('theme') || 'dark');
$('themebtn').onclick = () => applyTheme(document.documentElement.getAttribute('data-theme') === 'light' ? 'dark' : 'light');

// Trong app Tauri: gọi lệnh Rust nội bộ (cùng API với hub HTTP)
const native = window.__TAURI__?.core.invoke;
async function call(command, args = {}) {
  if (native) return native('hub_call', { command, args });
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

let tvs = [], current = store.get('tv'), appsFor = null, inputsFor = null;
let guardFor = null, guardView = null, rulesFor = null, volBusy = false, lastQuizKey = '', excludedDraft = [], activeTab = 'ctrl', rulesDirty = false, seq = 0;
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
function show(id) {
  for (const s of ['login', 'empty', 'remote']) $(s).hidden = s !== id;
  $('bnav').hidden = id !== 'remote';
  $('diagbtn').hidden = id !== 'remote';
}

function switchTab(tab) {
  activeTab = tab;
  for (const t of ['ctrl', 'rules', 'report']) $(`pane_${t}`).hidden = t !== tab;
  document.querySelectorAll('#bnav button').forEach(b => b.classList.toggle('active', b.dataset.tab === tab));
  if (tab === 'rules' && guardView && !rulesDirty) fillRulesForm(guardView.config, current);
  if (tab === 'report') { loadReport(); loadKidTv(); }
}
document.querySelectorAll('#bnav button').forEach(b => b.onclick = () => switchTab(b.dataset.tab));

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
  if (guardFor !== t.id) {
    // Đổi tivi: bỏ hết số liệu cũ, tránh hiện hay lưu nhầm luật của tivi khác
    guardFor = t.id; guardView = null; rulesFor = null; setRulesDirty(false); loadGuard();
  }
  show('remote');
  const tabs = $('tabs');
  tabs.hidden = tvs.length < 2;
  tabs.replaceChildren(...tvs.map(x => {
    const b = document.createElement('button');
    b.textContent = x.name; b.setAttribute('aria-pressed', x.id === current);
    b.onclick = () => {
      current = x.id; store.set('tv', x.id);
      appsFor = null; inputsFor = null;
      const left = b.offsetLeft - (tabs.clientWidth - b.offsetWidth) / 2;
      render(); tabs.scrollLeft = left;
    };
    return b;
  }));
  $('name').textContent = t.name;
  $('state').textContent = !t.online ? 'Không trả lời' : t.power === 'on' ? 'Đang bật'
    : t.power ? 'Đang chờ' : 'Đã kết nối';
  $('state').classList.toggle('on', t.online && t.power !== 'standby');
  $('fgbadge').hidden = !t.foreground_app;
  if (t.foreground_app) $('fgbadge').textContent = `Đang mở: ${t.foreground_app}`;

  $('volcard').hidden = !t.volume;
  if (t.volume && !volBusy) {
    $('volslider').value = t.volume.volume;
    $('volval').textContent = t.volume.muted ? '🔇' : t.volume.volume;
  }

  document.querySelectorAll('[data-key]').forEach(b => { b.hidden = !t.keys.includes(b.dataset.key); });
  document.querySelectorAll('.rocker, .mid, .media').forEach(g => {
    g.hidden = !g.querySelector('[data-key]:not([hidden])');
  });
  $('inputsbox').hidden = !t.has_inputs;
  $('textbtn').hidden = !t.has_text;
  $('pinbtn').hidden = false;
  $('pinbtn').textContent = native ? 'Mã PIN' : 'Đổi mã PIN';
  $('logoutbtn').hidden = Boolean(native);
  $('locknote').hidden = !t.lock_note;
  $('locknote').textContent = t.lock_note || '';
  $('alertcard').hidden = Boolean(t.lock_note) || t.brand !== 'lg';
  document.querySelectorAll('[data-lg]').forEach(e => { e.hidden = t.brand !== 'lg'; });

  if (t.online && appsFor !== t.id) loadApps();
  if (!t.online && appsFor !== t.id) appsNote('Danh sách hiện khi tivi trả lời.');
  if (t.has_inputs && t.online && inputsFor !== t.id) loadInputs();
  if (t.has_inputs && !t.online && inputsFor !== t.id) inputsNote('Danh sách hiện khi tivi trả lời.');
  renderGuard();
}
function appsNote(text) { const p = document.createElement('p'); p.textContent = text; $('apps').replaceChildren(p); }
function inputsNote(text) { const p = document.createElement('p'); p.textContent = text; $('inputs').replaceChildren(p); }

async function refresh() {
  if (document.hidden) return;
  if (!native && !store.get('token')) return show('login');
  const n = ++seq;
  try {
    const list = await call('list');
    if (n === seq) { tvs = list; render(); if (current) loadGuard(); }
  } catch (e) { toast(e); }
}

async function loadGuard() {
  if (!current || (!native && !store.get('token'))) return;
  const id = current;
  try { showGuard(id, await call('guard_get', { id })); } catch {}
}

// Trả lời đến muộn, sau khi đã chuyển sang tivi khác, thì bỏ qua
function showGuard(id, view) {
  if (id !== current) return;
  guardView = view;
  if (rulesFor !== id && !rulesDirty) fillRulesForm(view.config, id);
  renderGuard();
}
async function guardCall(command, args = {}) {
  const id = current;
  showGuard(id, await call(command, { id, ...args }));
}

function renderGuard() {
  const phase = guardView?.state?.phase, noLock = Boolean(tv()?.lock_note);
  const locked = phase === 'locked', quizzing = phase === 'quiz_pending', watching = phase === 'watching';
  $('guardcard').hidden = !guardView || noLock;
  $('lockcard').hidden = !locked || noLock;
  $('quizcard').hidden = !quizzing || noLock;
  $('rulesform').hidden = rulesFor !== current;
  $('rulesnote').hidden = rulesFor === current;
  if (!guardView) return;
  const { config: c, state: st, daily: d } = guardView;

  $('d_used').textContent = `${d.used_mins}p`;
  $('d_rem').textContent = `${d.remaining_mins}p`;
  const parentOn = d.parent_mode_secs > 0;
  $('btn_parent').classList.toggle('active-green', parentOn);
  $('btn_parent').textContent = parentOn ? `👔 Đang Bố Mẹ (${Math.ceil(d.parent_mode_secs / 60)}p)` : '👔 Bố Mẹ xem (2h)';

  if (watching) {
    lastQuizKey = '';
    $('gstatus').textContent = `Phiên đang đếm: còn ${fmtTime(st.remaining_secs)}`;
    $('gextra').textContent = st.next_quiz_secs != null ? `Bài tập sau ${fmtTime(st.next_quiz_secs)}` : '';
    $('btn_sess').textContent = '⏹ Dừng hẹn giờ phiên (PIN)';
  } else if (locked) {
    lastQuizKey = '';
    $('gstatus').textContent = st.indefinite ? `Đang khóa: ${st.reason}` : `Đang khóa · ${fmtTime(st.remaining_secs)}`;
    $('gextra').textContent = '';
    $('btn_sess').textContent = '🔓 Mở khóa (PIN phụ huynh)';
    $('lockmsg').textContent = st.message || c.message;
    $('lockclock').hidden = Boolean(st.indefinite);
    if (!st.indefinite) $('lockclock').textContent = fmtTime(st.remaining_secs);
    $('lockreason').textContent = st.resume_quiz ? `${st.reason} · Hết phạt sẽ làm câu hỏi mới` : st.reason;
  } else if (quizzing) {
    const q = st.question;
    $('gstatus').textContent = 'Đang chờ giải bài tập';
    $('gextra').textContent = `${SUBJ[q.subject] || ''} · Lớp ${q.grade}`;
    $('quizmeta').textContent = `Bài tập ${SUBJ[q.subject] || ''} · Lớp ${q.grade}`;
    $('quizprompt').textContent = q.prompt;
    const key = `${q.subject}|${q.grade}|${q.prompt}|${q.options.join('|')}`;
    if (key !== lastQuizKey) {
      lastQuizKey = key;
      $('quizopts').replaceChildren(...q.options.map((opt, idx) => {
        const b = document.createElement('button');
        b.textContent = opt; b.onclick = () => answerQuiz(idx);
        return b;
      }));
    }
  } else {
    lastQuizKey = '';
    $('gstatus').textContent = c.auto_daily
      ? `Tự canh ${d.is_weekend ? 'cuối tuần' : 'ngày thường'}: ${d.limit_mins}p${d.bonus_mins ? ` (+${d.bonus_mins}p)` : ''}`
      : `Hẹn phiên: xem ${c.watch_mins}p · khóa ${c.lock_mins}p`;
    $('gextra').textContent = d.overtime_attempts ? `Cố mở quá giờ: ${d.overtime_attempts}` : '';
    $('btn_sess').textContent = `▶ Bắt đầu hẹn giờ phiên (${c.watch_mins}p)`;
  }
}

function setRulesDirty(dirty) {
  rulesDirty = dirty;
  const btn = $('rulesform')?.querySelector('button[type=submit]');
  if (btn) btn.textContent = dirty ? '💾 Lưu thay đổi (chưa lưu)' : '💾 Lưu toàn bộ luật giám sát';
}
$('rulesform').addEventListener('input', () => setRulesDirty(true));
$('rulesform').addEventListener('change', () => setRulesDirty(true));

function renderExcluded() {
  $('exlist').replaceChildren(...excludedDraft.map(app => {
    const span = document.createElement('span'); span.className = 'pill';
    span.append(document.createTextNode(app));
    const x = document.createElement('button'); x.type = 'button'; x.textContent = '×';
    x.onclick = () => { excludedDraft = excludedDraft.filter(a => a !== app); renderExcluded(); setRulesDirty(true); };
    span.append(x);
    return span;
  }));
}

function fillRulesForm(c, id) {
  rulesFor = id;
  setRulesDirty(false);
  $('r_auto').checked = Boolean(c.auto_daily);
  $('r_wd').value = c.weekday_limit_mins;
  $('r_we').value = c.weekend_limit_mins;
  $('r_w10').checked = Boolean(c.warn_10m);
  $('r_w2').checked = Boolean(c.warn_2m);
  $('r_sleep').checked = Boolean(c.sleep_enabled);
  $('r_ss').value = c.sleep_start;
  $('r_se').value = c.sleep_end;
  $('r_study').checked = Boolean(c.study_enabled);
  $('r_ts').value = c.study_start;
  $('r_te').value = c.study_end;
  $('r_watch').value = c.watch_mins;
  $('r_lock').value = c.lock_mins;
  $('r_msg').value = c.message;
  // Ngoài LG, màn hình đỏ không mở được nên hub tắt tivi thay thế
  $('r_mode').value = tv()?.brand !== 'lg' && c.enforce_mode === 'tv_screen' ? 'power_off' : c.enforce_mode;
  $('r_quiz').checked = Boolean(c.quiz_enabled);
  $('r_qint').value = c.quiz_interval_mins;
  $('r_qpen').value = c.quiz_penalty_mins;
  $('r_grade').value = String(c.grade);
  $('r_subj').value = c.subject;
  $('r_exn').value = c.extra_requests_per_day;
  $('r_exm').value = c.extra_request_bonus_mins;
  $('r_lockyt').checked = Boolean(c.lock_youtube_to_kidtv);
  $('r_tgchat').value = c.telegram_chat_id || '';
  $('r_tgtok').value = '';
  $('r_tgtok').placeholder = c.telegram_configured ? 'Đã lưu — để trống để giữ nguyên' : '123456:ABC-DEF...';
  excludedDraft = [...(c.excluded_apps || [])];
  renderExcluded();
}

$('exadd').onclick = () => {
  const v = $('exinput').value.trim();
  if (v && !excludedDraft.includes(v)) { excludedDraft.push(v); renderExcluded(); setRulesDirty(true); }
  $('exinput').value = '';
};
$('exaddfg').onclick = () => {
  const fg = tv()?.foreground_app;
  if (!fg) return toast('Chưa đọc được app đang mở trên TV.');
  if (!excludedDraft.includes(fg)) { excludedDraft.push(fg); renderExcluded(); setRulesDirty(true); toast(`Đã thêm ${fg} — bấm Lưu để áp dụng`); }
};

$('rulesform').onsubmit = async e => {
  e.preventDefault();
  const id = rulesFor;
  if (id !== current) return toast('Luật của tivi này chưa tải xong, thử lại sau giây lát.');
  const num = (field, fallback) => {
    const n = Math.round(Number($(field).value));
    return $(field).value !== '' && Number.isFinite(n) && n >= 0 ? n : fallback;
  };
  const config = {
    auto_daily: $('r_auto').checked,
    weekday_limit_mins: num('r_wd', 60),
    weekend_limit_mins: num('r_we', 120),
    warn_10m: $('r_w10').checked,
    warn_2m: $('r_w2').checked,
    sleep_enabled: $('r_sleep').checked,
    sleep_start: $('r_ss').value || '21:00',
    sleep_end: $('r_se').value || '07:00',
    study_enabled: $('r_study').checked,
    study_start: $('r_ts').value || '19:00',
    study_end: $('r_te').value || '20:30',
    watch_mins: num('r_watch', 15),
    lock_mins: num('r_lock', 15),
    message: $('r_msg').value.trim(),
    enforce_mode: $('r_mode').value,
    quiz_enabled: $('r_quiz').checked,
    quiz_interval_mins: num('r_qint', 5),
    quiz_penalty_mins: num('r_qpen', 1),
    grade: num('r_grade', 1),
    subject: $('r_subj').value,
    extra_requests_per_day: num('r_exn', 0),
    extra_request_bonus_mins: num('r_exm', 15),
    excluded_apps: excludedDraft,
    lock_youtube_to_kidtv: $('r_lockyt').checked,
    telegram_bot_token: $('r_tgtok').value.trim() || '__KEEP__',
    telegram_chat_id: $('r_tgchat').value.trim()
  };
  await run(async () => {
    const v = await call('guard_set', { id, config });
    if (id === current) { setRulesDirty(false); rulesFor = null; }
    showGuard(id, v);
  }, 'Đã lưu toàn bộ luật giám sát');
};

$('tgtest').onclick = () => run(() => call('telegram_test', { id: current }), 'Đã gửi tin nhắn thử tới Telegram!');

async function unlockGuard() {
  const pin = await ask('Nhập mã PIN phụ huynh để mở khóa / dừng', 'Xác nhận', '');
  if (!pin) return;
  await run(() => guardCall('guard_stop', { pin }), 'Đã mở khóa TV');
}
async function answerQuiz(choice) {
  await run(async () => {
    const id = current, res = await call('guard_answer', { id, choice });
    showGuard(id, res.view);
    toast(res.correct ? 'Chính xác! Chúc bé xem tiếp vui vẻ!' : `Chưa đúng (Đáp án: ${res.expected}). Bị khóa thêm thời gian!`, 4500);
  });
}

$('btn_bonus').onclick = () => run(() => guardCall('guard_bonus', { mins: 15 }), 'Đã thưởng thêm +15 phút!');
$('btn_parent').onclick = () => {
  const on = !(guardView?.daily?.parent_mode_secs > 0);
  run(() => guardCall('guard_parent', { enable: on, mins: 120 }),
    on ? 'Đã bật chế độ Bố Mẹ xem (2 tiếng)' : 'Đã tắt chế độ Bố Mẹ — canh bé lại');
};
$('btn_lock').onclick = () => run(() => guardCall('guard_lock_now', { message: $('quickmsg').value.trim() }), 'Đã khóa TV');
$('btn_quiz').onclick = () => run(() => guardCall('guard_quiz_now'), 'Đã ra bài tập trên tivi');
$('btn_sess').onclick = () => {
  if (!guardView || guardView.state.phase === 'idle') {
    run(() => guardCall('guard_start'), 'Đã bắt đầu đếm giờ phiên');
  } else unlockGuard();
};
$('lockunlock').onclick = unlockGuard;
$('quizunlock').onclick = unlockGuard;

const sendRedAlert = msg => run(() => guardCall('guard_lock_now', { message: msg }), 'Đã khóa TV kèm lời nhắn');
$('quicksend').onclick = () => { const m = $('quickmsg').value.trim(); if (m) sendRedAlert(m); };
document.querySelectorAll('[data-preset]').forEach(b => b.onclick = () => sendRedAlert(b.dataset.preset));

$('volslider').onchange = async () => {
  await run(() => call('set_volume', { id: current, volume: Number($('volslider').value) }));
  volBusy = false;
};
$('volslider').oninput = () => { volBusy = true; $('volval').textContent = $('volslider').value; };

// Tab 3: Báo cáo & KidTiVi
async function loadReport() {
  if (!current) return;
  try {
    const r = await call('guard_report', { id: current });
    $('overtime_note').textContent = `Hôm nay: ${r.today_mins}/${r.limit_mins} phút · Cố mở quá giờ: ${r.overtime_today} lần`;
    const maxM = Math.max(10, ...r.days.map(d => d.mins));
    $('bars').replaceChildren(...r.days.map(d => {
      const col = document.createElement('div'); col.className = 'barcol';
      const val = document.createElement('small'); val.textContent = `${d.mins}p`;
      const fill = document.createElement('div'); fill.className = 'barfill';
      fill.style.height = `${Math.max(6, Math.round((d.mins / maxM) * 84))}px`;
      const lbl = document.createElement('small'); lbl.textContent = d.date.slice(5);
      col.append(val, fill, lbl);
      return col;
    }));
    if (!r.apps.length) {
      $('appusage').innerHTML = '<p style="font-size:13px">Chưa có dữ liệu ứng dụng (cần bật Tự động đếm giờ trên TV LG).</p>';
    } else {
      $('appusage').replaceChildren(...r.apps.map(a => {
        const row = document.createElement('div'); row.className = 'listrow';
        row.innerHTML = `<span></span><b></b>`;
        row.firstChild.textContent = a.app; row.lastChild.textContent = `${a.mins} phút`;
        return row;
      }));
    }
  } catch {}
}
$('reloadrep').onclick = loadReport;

async function loadKidTv() {
  try {
    const st = await call('kidtv_state');
    renderKidTv(st);
  } catch {}
}
function renderKidTv(st) {
  if (!st.channels.length) {
    $('k_channels').innerHTML = '<p style="font-size:13px">Chưa có kênh nào. Hãy thêm kênh YouTube sạch ở trên.</p>';
  } else {
    $('k_channels').replaceChildren(...st.channels.map(c => {
      const row = document.createElement('div'); row.className = 'listrow';
      const left = document.createElement('span'); left.textContent = c.name;
      const del = document.createElement('button'); del.className = 'link'; del.style.color = 'var(--red)'; del.textContent = 'Xóa';
      del.onclick = () => run(async () => renderKidTv(await call('kidtv_remove', { channel: c.channel_id })), 'Đã xóa kênh');
      row.append(left, del);
      return row;
    }));
  }
  if (!st.history.length) {
    $('k_history').innerHTML = '<p style="font-size:13px">Bé chưa xem video nào trên KidTiVi.</p>';
  } else {
    $('k_history').replaceChildren(...st.history.slice(0, 20).map(h => {
      const row = document.createElement('div'); row.className = 'listrow';
      const left = document.createElement('span'); left.textContent = h.title;
      const right = document.createElement('small'); right.style.color = 'var(--dim)'; right.textContent = h.channel_name;
      row.append(left, right);
      return row;
    }));
  }
}
$('k_add').onclick = async () => {
  const channel = $('k_url').value.trim(), name = $('k_name').value.trim();
  if (!channel) return;
  toast('Đang tìm kênh YouTube…', 15000);
  if (await run(async () => renderKidTv(await call('kidtv_add', { channel, name })), 'Đã thêm kênh sạch!')) {
    $('k_url').value = ''; $('k_name').value = '';
  }
};
$('k_clear').onclick = () => run(async () => renderKidTv(await call('kidtv_clear_history')), 'Đã xóa lịch sử');
$('openkidtv').onclick = () => run(() => call('kidtv_open', { id: current }), 'Đã bắn KidTiVi lên TV!');

// Apps & Inputs
async function loadApps() {
  const id = current; appsFor = id; appsNote('Đang tải…');
  try {
    const list = await call('apps', { id });
    if (id !== current) return;
    if (!list.length) return appsNote('Tivi không trả về ứng dụng nào.');
    $('apps').replaceChildren(...list.map(a => {
      const b = document.createElement('button'); b.textContent = a.name;
      b.onclick = () => run(() => call('launch', { id, app: a.id }), `Đang mở ${a.name}`);
      return b;
    }));
  } catch (e) { if (id === current) appsNote(e); }
}
$('loadapps').onclick = loadApps;

async function loadInputs() {
  const id = current; inputsFor = id; inputsNote('Đang tải…');
  try {
    const list = await call('inputs', { id });
    if (id !== current) return;
    if (!list.length) return inputsNote('Không thấy nguồn vào nào.');
    $('inputs').replaceChildren(...list.map(inp => {
      const b = document.createElement('button'); b.textContent = inp.name;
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
    while (held && ok) { ok = await press(b.dataset.key); await new Promise(r => setTimeout(r, 110)); }
  });
  for (const ev of ['pointerup', 'pointercancel', 'lostpointercapture']) b.addEventListener(ev, stop);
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
  async diagnose() {
    if (!current) return;
    toast('Đang kiểm tra nhanh TV…', 10000);
    await run(async () => {
      const r = await call('diagnose', { id: current });
      toast(`${r.online ? '✅' : '⚠️'} ${r.name} (${r.ip}) · Cổng mở: ${r.ports_open.join(', ') || 'không'} · ${r.hint}`, 7000);
    });
  },
  async addapp() {
    const id = current;
    const app = await ask('Mã ứng dụng (ví dụ: 3201606009684)', 'Tiếp', '');
    if (!app || !app.trim()) return;
    const name = await ask('Tên hiển thị', 'Lưu', '');
    if (name !== null && await run(() => call('add_app', { id, app, name }), 'Đã thêm ứng dụng')) { appsFor = null; loadApps(); }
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
    if (await ask(`Gỡ ${tv().name}?`, 'Gỡ') && await run(() => call('remove', { id }), 'Đã gỡ tivi')) refresh();
  },
  async changepin() {
    if (native) {
      const now = await call('pin');
      const new_pin = await ask('Mã PIN để mở khóa và đăng nhập điện thoại khác (6–20 số)', 'Lưu', now);
      if (new_pin && new_pin.trim() !== now) await run(() => call('set_pin', { new_pin }), 'Đã đổi mã PIN');
      return;
    }
    const pin = await ask('Nhập mã PIN hiện tại', 'Tiếp', '');
    if (!pin) return;
    const new_pin = await ask('Nhập mã PIN mới (6–20 số, để trống để tự sinh)', 'Đổi PIN', '');
    if (new_pin === null) return;
    await run(() => call('change_pin', { pin, new_pin }), p => `Đã đổi mã PIN mới: ${p} (các máy khác đã đăng xuất)`);
  },
  async logout() {
    if (!await ask('Đăng xuất thiết bị này khỏi bộ trung tâm?', 'Đăng xuất')) return;
    try { await call('logout'); } catch {}
    store.set('token', null);
    tvs = []; appsFor = null; inputsFor = null; guardFor = null; guardView = null; rulesFor = null;
    show('login');
  }
};
document.querySelectorAll('[data-act]').forEach(b => b.onclick = () => acts[b.dataset.act](b));

document.addEventListener('visibilitychange', async () => {
  if (document.hidden) return;
  // Chỉ app chạy hub ngay trên máy này mới mất kết nối tivi khi máy ngủ
  if (native) { try { await call('reset'); } catch {} }
  refresh();
});
setInterval(() => {
  if (!guardView || document.hidden) return;
  const st = guardView.state;
  if (st.phase === 'watching') {
    if (st.remaining_secs > 0) st.remaining_secs--;
    if (st.next_quiz_secs != null && st.next_quiz_secs > 0) st.next_quiz_secs--;
    renderGuard();
    if (st.remaining_secs === 0 || st.next_quiz_secs === 0) loadGuard();
  } else if (st.phase === 'locked' && !st.indefinite) {
    if (st.remaining_secs > 0) st.remaining_secs--;
    renderGuard();
    if (st.remaining_secs === 0) loadGuard();
  }
}, 1000);
setInterval(refresh, 6000);
(async () => {
  try {
    const v = native ? await native('hub_call', { command: 'version', args: {} }) : await (await fetch('/api/version')).json();
    if (v?.version) { $('vertag').textContent = `v${v.version}`; $('vertag').title = v.git || ''; }
  } catch {}
})();
refresh();
