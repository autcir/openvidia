(() => {
  const TAB_IDS = ['bench', 'providers', 'brain'];
  const REFRESH_MS = 5000;

  function $(id) {
    return document.getElementById(id);
  }

  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function text(node, value) {
    node.textContent = value == null ? '' : String(value);
  }

  function make(tag, className, value) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (value !== undefined) text(el, value);
    return el;
  }

  // Provider logos come from the local proxy (port 1919). The catalog is read
  // once, before the rows are drawn: unknown families keep the monogram and no
  // row triggers its own request.
  const LOGO_BASE = 'http://127.0.0.1:1919';
  let logoCatalog = null;
  let logoCatalogPending = null;

  async function loadLogoCatalog() {
    if (logoCatalog) return logoCatalog;
    if (logoCatalogPending) return logoCatalogPending;
    logoCatalogPending = fetch(LOGO_BASE + '/logos/catalog.json')
      .then((r) => (r.ok ? r.json() : null))
      .then((body) => {
        logoCatalog = body && typeof body === 'object' && !Array.isArray(body) ? body : {};
        return logoCatalog;
      })
      .catch(() => {
        // The proxy is down or unreachable: monograms only, never a broken row.
        logoCatalog = {};
        return logoCatalog;
      });
    return logoCatalogPending;
  }

  function familyOf(id, provider) {
    const head = String(id || '').split('/')[0] || '';
    return (head || provider || '').toLowerCase();
  }

  function monogramColor(family) {
    let hash = 0;
    for (const ch of family) hash = (hash * 31 + ch.charCodeAt(0)) % 360;
    return 'hsl(' + hash + ' 62% 42%)';
  }

  function logoMark(family) {
    if (!family) return null;
    // The catalog comes from the proxy, not from the harness.
  const url = logoCatalog[family] ? logoCatalog[family] : null;
    const wrap = make('span', 'sq-model-mark');
    if (url) {
      const img = document.createElement('img');
      img.className = 'sq-logo';
      img.src = LOGO_BASE + url;
      img.alt = '';
      img.width = 18;
      img.height = 18;
      img.loading = 'lazy';
      img.addEventListener('error', () => {
        wrap.className = 'sq-model-mark sq-model-mark-text';
        wrap.style.background = monogramColor(family);
        text(wrap, family.slice(0, 1).toUpperCase());
      });
      wrap.appendChild(img);
    } else {
      wrap.className = 'sq-model-mark sq-model-mark-text';
      wrap.style.background = monogramColor(family);
      text(wrap, family.slice(0, 1).toUpperCase());
    }
    wrap.title = family;
    return wrap;
  }

  function fmtScore(score) {
    if (typeof score !== 'number' || !Number.isFinite(score)) return '-';
    return score.toFixed(2);
  }

  function fmtSeconds(seconds) {
    if (typeof seconds !== 'number' || !Number.isFinite(seconds)) return '-';
    return String(seconds);
  }

  function fmtWhen(when) {
    if (!when) return '-';
    const d = new Date(when);
    if (Number.isNaN(d.getTime())) return String(when);
    // Locale-neutral on purpose: 12/10 means two different days to two different readers.
    const two = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}`;
  }

  function statusFor(tab, message, isError) {
    const el = $(tab.statusId);
    if (!el) return;
    text(el, message);
    el.classList.toggle('error', Boolean(isError));
  }

  // Last Team tab the user picked, kept across homes.
  let lastTeamTab = 'bench';
  // Set only by an explicit click on one of our tabs, so a native Board view is
  // never stolen on load.
  let chosenTeamTab = null;
  // Last native tab active before we moved away, restored when we come back.
  let lastNativeTab = null;

  let standalone = null;
  let standaloneNav = null;
  let standaloneBody = null;
  let currentHome = null;

  function ourButtons() {
    return TAB_IDS.map((id) => document.getElementById(`tabbtn-${id}`)).filter(Boolean);
  }

  function ourSections() {
    return TAB_IDS.map((id) => document.getElementById(`tab-${id}`)).filter(Boolean);
  }

  // Same rule as the native selectTab: one tab and one panel active at a time.
  function selectTab(tabId) {
    document.querySelectorAll('.tab').forEach((x) => {
      const on = x.dataset.tab === tabId;
      x.classList.toggle('active', on);
      x.setAttribute('aria-selected', String(on));
      x.tabIndex = on ? 0 : -1;
    });
    document.querySelectorAll('.tab-body').forEach((x) => {
      x.classList.toggle('active', x.id === `tab-${tabId}`);
    });
  }

  function rememberTeamTab(tabId) {
    if (!TAB_IDS.includes(tabId)) return;
    lastTeamTab = tabId;
    chosenTeamTab = tabId;
  }

  function buildStandalone() {
    if (standalone) return;
    standalone = make('div');
    standalone.id = 'team-standalone';
    standalone.className = 'team-standalone hidden';
    const header = make('div', 'team-standalone-header');
    header.appendChild(make('span', 'team-standalone-title', 'Team'));
    standaloneNav = make('nav', 'tabs team-standalone-tabs');
    standaloneNav.setAttribute('role', 'tablist');
    standaloneNav.setAttribute('aria-label', 'Team views');
    header.appendChild(standaloneNav);
    standaloneBody = make('div', 'team-standalone-body');
    standalone.appendChild(header);
    standalone.appendChild(standaloneBody);
    document.body.appendChild(standalone);
    wireNav(standaloneNav);
  }

  function boardVisible() {
    const board = $('board');
    return Boolean(board && !board.classList.contains('hidden'));
  }

  function scrollActiveIntoView(nav) {
    if (!nav) return;
    const active = nav.querySelector('.tab.active');
    if (!active || typeof nav.scrollWidth !== 'number' || nav.scrollWidth <= nav.clientWidth) return;
    const left = active.offsetLeft;
    const right = left + active.offsetWidth;
    if (left < nav.scrollLeft) nav.scrollLeft = left;
    else if (right > nav.scrollLeft + nav.clientWidth) nav.scrollLeft = right - nav.clientWidth;
  }

  function moveToBoard() {
    const nav = document.querySelector('#board .tabs');
    const main = document.querySelector('#board .main');
    if (!nav || !main) return false;
    for (const btn of ourButtons()) nav.appendChild(btn);
    for (const sec of ourSections()) main.appendChild(sec);
    if (standalone) standalone.classList.add('hidden');
    const empty = $('empty');
    if (empty) empty.classList.remove('team-empty-compact');
    if (chosenTeamTab) selectTab(chosenTeamTab);
    else selectTab(lastNativeTab || 'feed');
    window.scrollTo(0, 0);
    wireNav(nav);
    scrollActiveIntoView(nav);
    return true;
  }

  function moveToStandalone() {
    buildStandalone();
    // The board may already be hidden, but its buttons still carry the last
    // native selection; keep it to restore on the way back.
    const active = document.querySelector('#board .tab.active[data-tab]');
    if (active && !TAB_IDS.includes(active.dataset.tab)) lastNativeTab = active.dataset.tab;
    for (const btn of ourButtons()) standaloneNav.appendChild(btn);
    for (const sec of ourSections()) standaloneBody.appendChild(sec);
    selectTab(chosenTeamTab || lastTeamTab || 'bench');
    standalone.classList.remove('hidden');
    const empty = $('empty');
    const compact = Boolean(empty) && !empty.classList.contains('hidden');
    if (empty) empty.classList.toggle('team-empty-compact', compact);
    document.body.classList.add('team-standalone-mode');
    if (standaloneBody) standaloneBody.scrollTop = 0;
    wireNav(standaloneNav);
    scrollActiveIntoView(standaloneNav);
  }

  function syncPlacement(force) {
    const nav = document.querySelector('#board .tabs');
    const main = document.querySelector('#board .main');
    if (!nav || !main) return;
    if (ourButtons().length === 0) return;
    wireOurButtons();
    const home = boardVisible() ? 'board' : 'standalone';
    if (home === currentHome && !force) return;
    if (home === 'board') {
      if (!moveToBoard()) return;
    } else {
      moveToStandalone();
    }
    currentHome = home;
    scheduleVisibleRefresh();
  }

  function wireNav(nav) {
    if (!nav || nav.dataset.sqKeys === '1') return;
    nav.dataset.sqKeys = '1';
    // Capture phase: the native tablist key handler is a bubble listener on
    // this same nav, and it would move focus onto a native tab instead.
    nav.addEventListener('keydown', (e) => {
      const focused = document.activeElement;
      if (!focused || !ourButtons().includes(focused)) return;
      const tabs = Array.from(nav.querySelectorAll('.tab[data-tab]:not(.hidden)'));
      const i = tabs.indexOf(focused);
      if (i < 0) return;
      let next = null;
      if (e.key === 'ArrowRight') next = tabs[(i + 1) % tabs.length];
      else if (e.key === 'ArrowLeft') next = tabs[(i - 1 + tabs.length) % tabs.length];
      else if (e.key === 'Home') next = tabs[0];
      else if (e.key === 'End') next = tabs[tabs.length - 1];
      if (!next) return;
      e.preventDefault();
      e.stopPropagation();
      next.focus();
      next.click();
    }, true);
  }

  function wireOurButtons() {
    for (const btn of ourButtons()) {
      if (btn.dataset.sqWired === '1') continue;
      btn.dataset.sqWired = '1';
      btn.addEventListener('click', () => {
        rememberTeamTab(btn.dataset.tab);
        selectTab(btn.dataset.tab);
        // A new panel starts at its top, not at the previous panel's offset.
        if (currentHome === 'standalone' && standaloneBody) standaloneBody.scrollTop = 0;
        else window.scrollTo(0, 0);
        scrollActiveIntoView(btn.parentElement);
        scheduleVisibleRefresh();
      });
    }
  }

  function wireNativeTabClicks() {
    document.addEventListener('click', (e) => {
      const btn = e.target && e.target.closest ? e.target.closest('.tab[data-tab]') : null;
      if (!btn || TAB_IDS.includes(btn.dataset.tab)) return;
      // A native tab was chosen: stop re-activating our own tab on the next move.
      chosenTeamTab = null;
    }, true);
  }

  async function fetchJson(url) {
    const res = await fetch(url, { headers: { 'Accept': 'application/json' } });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return await res.json();
  }

  function renderBench(data) {
    const body = $('sq-bench-body');
    if (!body) return;
    clear(body);
    const rows = Array.isArray(data.rows) ? data.rows : [];
    if (rows.length === 0) {
      const tr = document.createElement('tr');
      const td = document.createElement('td');
      td.colSpan = 7;
      td.className = 'sq-empty';
      text(td, data.error ? `No bench data. ${data.error}` : 'No bench data available.');
      tr.appendChild(td);
      body.appendChild(tr);
      return;
    }

    for (const row of rows) {
      const tr = document.createElement('tr');
      const tdModel = document.createElement('td');
      const modelCell = make('div', 'sq-model-cell');
      const mark = logoMark(familyOf(row.id, row.provider));
      if (mark) modelCell.appendChild(mark);
      modelCell.appendChild(make('span', 'sq-model-id', row.id || '-'));
      tdModel.appendChild(modelCell);
      const tdProvider = document.createElement('td');
      text(tdProvider, row.provider || '-');

      // Quality is the daily bench score (or the ranking's score when the
      // bench has not reached this model). Score below is live reliability.
      const tdQuality = document.createElement('td');
      text(tdQuality, fmtScore(row.quality));
      if (row.qualityStale) {
        tdQuality.className = 'sq-stale';
        tdQuality.title = 'Bench result is older than 24 hours';
      }

      const tdScore = document.createElement('td');
      const scoreWrap = make('div', 'sq-score');
      const scoreNum = make('span', '', fmtScore(row.score));
      const bar = make('span', 'sq-score-bar');
      const fill = make('span', 'sq-score-fill');
      const pct = typeof row.score === 'number' && Number.isFinite(row.score)
        ? Math.max(0, Math.min(100, row.score * 100))
        : 0;
      fill.style.width = `${pct}%`;
      bar.appendChild(fill);
      scoreWrap.appendChild(scoreNum);
      scoreWrap.appendChild(bar);
      tdScore.appendChild(scoreWrap);

      const tdSeconds = document.createElement('td');
      text(tdSeconds, fmtSeconds(row.seconds));
      const tdTokens = document.createElement('td');
      text(tdTokens, typeof row.tokensPerS === 'number' && Number.isFinite(row.tokensPerS)
        ? row.tokensPerS.toFixed(1)
        : '-');
      const tdWhen = document.createElement('td');
      text(tdWhen, fmtWhen(row.when));

      tr.appendChild(tdModel);
      tr.appendChild(tdProvider);
      tr.appendChild(tdQuality);
      tr.appendChild(tdScore);
      tr.appendChild(tdSeconds);
      tr.appendChild(tdTokens);
      tr.appendChild(tdWhen);
      body.appendChild(tr);
    }
  }

  function providerStatus(row) {
    if (row.quotaFinita) {
      if (row.resumeAt) {
        const d = new Date(row.resumeAt);
        const hhmm = Number.isNaN(d.getTime()) ? row.resumeAt : d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
        return { cls: 'quota', label: `quota ended, back at ${hhmm}` };
      }
      return { cls: 'quota', label: 'quota ended' };
    }
    const alive = row.live === true || row.probeOk === true || (Number(row.ok) > 0 && !row.quotaFinita);
    if (alive) return { cls: 'ok', label: row.live ? 'live' : 'ok' };
    return { cls: 'off', label: row.probeOk === false ? 'not live' : 'unknown' };
  }

  function renderProviders(data) {
    const root = $('sq-providers-cards');
    if (!root) return;
    clear(root);
    const providers = Array.isArray(data.providers) ? data.providers : [];
    const rows = Array.isArray(data.rows) ? data.rows : [];
    if (providers.length === 0) {
      root.appendChild(make('div', 'sq-empty', data.error ? `No provider data. ${data.error}` : 'No provider data available.'));
      return;
    }
    const rowsByProvider = new Map();
    for (const row of rows) {
      const list = rowsByProvider.get(row.provider) || [];
      list.push(row);
      rowsByProvider.set(row.provider, list);
    }

    for (const p of providers) {
      const card = make('section', 'sq-card');
      const head = make('div', 'sq-card-head');
      const title = make('h3', 'sq-card-title');
      const brand = logoMark(String(p.name || '').toLowerCase());
      if (brand) title.appendChild(brand);
      title.appendChild(make('span', '', p.name || 'provider'));
      head.appendChild(title);
      head.appendChild(make('div', 'sq-card-meta', `${p.alive || 0}/${p.models || 0} alive, ${p.exhausted || 0} exhausted`));
      card.appendChild(head);

      const list = make('ul', 'sq-model-list');
      const items = rowsByProvider.get(p.name) || [];
      for (const row of items) {
        const item = make('li', 'sq-model');
        const st = providerStatus(row);
        item.appendChild(make('span', `sq-dot ${st.cls}`));
        const main = make('div', 'sq-model-main');
        const idLine = make('div', 'sq-model-id');
        const rowMark = logoMark(familyOf(row.id, row.provider));
        if (rowMark) idLine.appendChild(rowMark);
        idLine.appendChild(make('span', '', row.id || '-'));
        main.appendChild(idLine);
        const parts = [st.label];
        if (row.minutesLeft > 0) parts.push(`${row.minutesLeft} min left`);
        // The last failure is shown only while it still explains the status; next to a working model it reads as a contradiction.
        if (row.lastReason && st.cls !== 'ok') parts.push(row.lastReason);
        main.appendChild(make('div', 'sq-model-sub', parts.join(' | ')));
        item.appendChild(main);
        list.appendChild(item);
      }
      card.appendChild(list);
      root.appendChild(card);
    }
  }

  function renderBrain(data) {
    const root = $('sq-brain-results');
    if (!root) return;
    clear(root);
    const sources = Array.isArray(data.sources) ? data.sources : [];
    let anyLine = false;
    for (const source of sources) {
      const lines = Array.isArray(source.lines) ? source.lines : [];
      if (lines.length === 0 && !source.error) continue;
      anyLine = anyLine || lines.length > 0;
      const box = make('section', 'sq-source');
      box.appendChild(make('h3', 'sq-source-title', source.title || source.source || 'source'));
      const meta = [];
      if (source.updated) meta.push(`updated ${fmtWhen(source.updated)}`);
      if (source.error) meta.push(source.error);
      if (meta.length > 0) box.appendChild(make('p', 'sq-source-meta', meta.join(' | ')));

      if (lines.length > 0) {
        const list = make('ul', 'sq-lines');
        for (const line of lines) {
          const item = make('li', 'sq-line');
          const num = make('span', 'sq-line-num', `L${line.n}:`);
          item.appendChild(num);
          item.appendChild(document.createTextNode(line.text || ''));
          list.appendChild(item);
        }
        box.appendChild(list);
      } else {
        box.appendChild(make('div', 'sq-empty', 'No matching lines.'));
      }
      root.appendChild(box);
    }

    if (!anyLine) {
      const msg = data.error ? `No notes available. ${data.error}` : 'No matching notes.';
      root.appendChild(make('div', 'sq-empty', msg));
    }
  }

  const controllers = {
    bench: { statusId: 'sq-bench-status', load: loadBench, timer: null, inflight: false },
    providers: { statusId: 'sq-providers-status', load: loadProviders, timer: null, inflight: false },
    brain: { statusId: 'sq-brain-status', load: loadBrain, timer: null, inflight: false },
  };

  async function loadBench() {
    const c = controllers.bench;
    if (c.inflight) return;
    c.inflight = true;
    try {
      await loadLogoCatalog();
      const data = await fetchJson('/team/api/bench');
      renderBench(data);
      const live = data.live && typeof data.live.models === 'number' ? data.live.models : 0;
      const rows = Array.isArray(data.rows) ? data.rows.length : 0;
      const trafficError = data.live && data.live.error ? ` Live traffic unavailable: ${data.live.error}.` : '';
      statusFor(c, data.error
        ? `Loaded ${rows} rows with warnings: ${data.error}.${trafficError}`
        : `Loaded ${rows} rows. ${live} measured by OpenVidia traffic.${trafficError}`, Boolean(data.error || trafficError));
    } catch (err) {
      renderBench({ rows: [], error: String(err && err.message ? err.message : err) });
      statusFor(c, `Could not load bench data: ${String(err && err.message ? err.message : err)}`, true);
    } finally {
      c.inflight = false;
    }
  }

  async function loadProviders() {
    const c = controllers.providers;
    if (c.inflight) return;
    c.inflight = true;
    try {
      await loadLogoCatalog();
      const data = await fetchJson('/team/api/providers');
      renderProviders(data);
      statusFor(c, data.error ? `Loaded with warnings: ${data.error}` : `Loaded ${Array.isArray(data.rows) ? data.rows.length : 0} models.`, Boolean(data.error));
    } catch (err) {
      renderProviders({ rows: [], providers: [], error: String(err && err.message ? err.message : err) });
      statusFor(c, `Could not load provider data: ${String(err && err.message ? err.message : err)}`, true);
    } finally {
      c.inflight = false;
    }
  }

  async function loadBrain() {
    const c = controllers.brain;
    if (c.inflight) return;
    c.inflight = true;
    try {
      const q = $('sq-brain-q') && $('sq-brain-q').value ? $('sq-brain-q').value.trim() : '';
      const data = await fetchJson(`/team/api/brain?q=${encodeURIComponent(q)}`);
      renderBrain(data);
      const count = Array.isArray(data.sources) ? data.sources.reduce((n, s) => n + (Array.isArray(s.lines) ? s.lines.length : 0), 0) : 0;
      statusFor(c, data.error ? `Loaded with warnings: ${data.error}` : `Showing ${count} lines.`, Boolean(data.error));
    } catch (err) {
      renderBrain({ sources: [], total: 0, error: String(err && err.message ? err.message : err) });
      statusFor(c, `Could not load notes: ${String(err && err.message ? err.message : err)}`, true);
    } finally {
      c.inflight = false;
    }
  }

  function isVisibleTab(tabId) {
    const btn = document.getElementById(`tabbtn-${tabId}`);
    const body = document.getElementById(`tab-${tabId}`);
    if (!btn || !body) return false;
    return btn.classList.contains('active') && body.classList.contains('active');
  }

  function stopTimer(c) {
    if (c.timer) {
      clearInterval(c.timer);
      c.timer = null;
    }
  }

  function startTimer(c) {
    stopTimer(c);
    c.timer = setInterval(() => {
      if (document.hidden) return;
      if (!isVisibleTab(c.name)) return;
      void c.load();
    }, REFRESH_MS);
  }

  controllers.bench.name = 'bench';
  controllers.providers.name = 'providers';
  controllers.brain.name = 'brain';

  function scheduleVisibleRefresh() {
    for (const id of TAB_IDS) {
      const c = controllers[id];
      if (isVisibleTab(id)) {
        startTimer(c);
        void c.load();
      } else {
        stopTimer(c);
      }
    }
  }

  function wireBrainSearch() {
    const input = $('sq-brain-q');
    if (!input) return;
    let timer = null;
    input.addEventListener('input', () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        if (isVisibleTab('brain')) void loadBrain();
      }, 250);
    });
  }

  function observeNativeView() {
    const targets = ['loading', 'board', 'empty'].map((id) => $(id)).filter(Boolean);
    if (targets.length === 0) {
      syncPlacement(true);
      return;
    }
    const obs = new MutationObserver(() => {
      syncPlacement(false);
    });
    for (const el of targets) obs.observe(el, { attributes: true, attributeFilter: ['class'] });
    syncPlacement(true);
  }

  function install() {
    // The host app ships no icon of its own: an empty data icon keeps the
  // favicon request from failing on the network tab.
  if (!document.querySelector('link[rel="icon"]')) {
    const icon = document.createElement('link');
    icon.rel = 'icon';
    icon.href = 'data:,';
    document.head.appendChild(icon);
  }
  wireOurButtons();
    wireNativeTabClicks();
    wireBrainSearch();
    observeNativeView();
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) scheduleVisibleRefresh();
    });
    // Native tab clicks may also deactivate ours; refresh whatever is visible.
    document.addEventListener('click', (e) => {
      const btn = e.target && e.target.closest ? e.target.closest('.tab[data-tab]') : null;
      if (!btn) return;
      const nav = btn.parentElement;
      if (nav) setTimeout(() => scrollActiveIntoView(nav), 0);
      setTimeout(scheduleVisibleRefresh, 0);
    });
    scheduleVisibleRefresh();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', install);
  } else {
    install();
  }
})();
