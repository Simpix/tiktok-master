(() => {
  const $ = (s) => document.querySelector(s);
  const $$ = (s) => Array.from(document.querySelectorAll(s));

  const MODE_CAPTIONS = {
    auto_smart: "Видео не перекодируется, если уже соответствует эталону 1080p H.264 + BT.709.",
    x264_master: "Аниме-эталон: libx264 High@L4.2, aq-mode 3, deblock -1,-1, чёткий лайнарт.",
    nvenc_rtx: "Аппаратный RTX NVENC p7 HQ: 2-pass fullres, spatial/temporal AQ, максимальная скорость.",
    copy_only: "Только копирование видеопотока (0% потерь). При необходимости правится звук и faststart.",
  };

  const MODE_ORDER = ["auto_smart", "x264_master", "nvenc_rtx", "copy_only"];

  let state = {
    settings: {},
    jobs: [],
    caps: {},
    openQa: new Set(),
    seenDone: new Set(),
    lastAnimatedCount: 0,
  };

  function send(cmd, payload = {}) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify({ cmd, payload }));
    }
  }

  function esc(str) {
    return String(str ?? "").replace(/[&<>"']/g, (c) => ({
      "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
    }[c]));
  }

  function fmtBytes(bytes) {
    const b = Number(bytes || 0);
    if (b <= 0) return "0 Б";
    const u = ["Б", "КБ", "МБ", "ГБ"];
    let v = b, i = 0;
    while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
    return `${v.toFixed(v >= 100 ? 0 : 1)} ${u[i]}`;
  }

  function updateSegThumb(engine) {
    const idx = Math.max(0, MODE_ORDER.indexOf(engine));
    const thumb = $("#seg-thumb");
    if (thumb) thumb.style.transform = `translateX(${idx * 100}%)`;
    $$("#engine-segmented .seg-btn").forEach((btn) => {
      const active = btn.dataset.engine === engine;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-selected", String(active));
    });
    const cap = $("#mode-caption");
    if (cap) {
      cap.style.opacity = "0";
      setTimeout(() => {
        cap.textContent = MODE_CAPTIONS[engine] || "";
        cap.style.opacity = "1";
      }, 90);
    }
  }

  function applySettings(s) {
    state.settings = s || {};
    updateSegThumb(s.engine || "auto_smart");
    $("#crf-slider").value = s.crf ?? 15;
    $("#crf-val").textContent = String(s.crf ?? 15);
    $("#bitrate-slider").value = s.max_bitrate_mbps ?? 20;
    $("#bitrate-val").textContent = `${s.max_bitrate_mbps ?? 20} Мбит/с`;
    $("#preset-select").value = s.x264_preset ?? "slow";
    $("#audio-select").value = String(s.audio_bitrate_kbps ?? 256);
    $("#res-select").value = s.resolution_policy ?? "1080p_fit";
    $("#fps-select").value = s.fps_policy ?? "keep";
    $("#opt-bt709").checked = Boolean(s.force_bt709);
    $("#opt-deband").checked = Boolean(s.deband);
    $("#opt-cas").checked = Boolean(s.cas_enabled);
    $("#cas-sub").hidden = !s.cas_enabled;
    $("#cas-slider").value = s.cas_strength ?? 0.25;
    $("#cas-val").textContent = Number(s.cas_strength ?? 0.25).toFixed(2);
    $("#opt-loudnorm").checked = Boolean(s.loudnorm);
    $("#opt-strip").checked = Boolean(s.strip_metadata);
    const dir = s.output_dir || "";
    $("#output-dir-label").textContent = dir || "Рядом с исходником";
    $("#output-dir-label").title = dir;
    $("#reset-folder-btn").hidden = !dir;
  }

  function patchSettings(patch) {
    send("update_settings", patch);
  }

  function jobBadgeHtml(j) {
    if (j.status === "queued" && j.source_info) {
      const r = j.source_info.recommendation;
      if (r === "stream_copy") return `<span class="status-pill pill-ok">Без потерь</span>`;
      if (r === "remux_audio") return `<span class="status-pill pill-info">Правка звука</span>`;
      return `<span class="status-pill pill-warn">Мастеринг</span>`;
    }
    if (j.status === "processing") return `<span class="status-pill pill-info">В работе</span>`;
    if (j.status === "done" && j.result?.qa) {
      const ok = j.result.qa.all_ok;
      return `<span class="status-pill ${ok ? "pill-ok" : "pill-warn"}">${j.result.qa.passed}/${j.result.qa.total} QA</span>`;
    }
    if (j.status === "cancelled") return `<span class="status-pill pill-neutral">Отменено</span>`;
    if (j.status === "error") return `<span class="status-pill pill-err">Ошибка</span>`;
    return "";
  }

  function renderJobCard(j, idx) {
    const info = j.source_info;
    const res = j.result;
    const metaParts = [];
    if (info) {
      metaParts.push(`${info.width}×${info.height}`);
      if (info.r_fps) metaParts.push(`${Number(info.r_fps).toFixed(info.r_fps % 1 ? 1 : 0)} fps`);
      metaParts.push(`${info.video_codec.toUpperCase()}${info.is_10bit ? " 10-bit" : ""}`);
      metaParts.push(`${info.video_bitrate_mbps} Мбит/с`);
      if (info.is_hdr) metaParts.push("HDR");
      else if (info.is_bt709) metaParts.push("BT.709");
      metaParts.push(fmtBytes(info.file_size));
    }

    const isOpen = state.openQa.has(j.id);
    const showCheck = j.status === "done" && res?.qa?.all_ok;

    let actions = "";
    if (j.status === "processing") {
      actions = `<button type="button" class="btn-outline btn-sm" data-cancel="${j.id}">Стоп</button>`;
    } else if (j.status === "done" && res) {
      actions = `
        <button type="button" class="btn-outline btn-sm" data-toggle-qa="${j.id}">${isOpen ? "Скрыть QA" : "Отчёт QA"}</button>
        <button type="button" class="btn-outline btn-sm" data-reveal="${esc(res.output_path)}">Открыть</button>
        <button type="button" class="btn-ghost btn-sm" data-del="${j.id}" aria-label="Удалить">×</button>`;
    } else {
      actions = `<button type="button" class="btn-ghost btn-sm" data-del="${j.id}" aria-label="Удалить">×</button>`;
    }

    const frac = Math.max(0, Math.min(1, (j.percent || 0) / 100));
    const eta = j.eta_sec != null && j.eta_sec > 0 ? ` · ~${j.eta_sec} с` : "";
    const spd = j.speed ? ` · ${j.speed}` : "";
    const fps = j.fps > 0 ? ` · ${j.fps} fps` : "";
    const rightMeta = j.status === "processing"
      ? `${(j.percent || 0).toFixed(0)}%${fps}${spd}${eta}`
      : j.status === "done" && res
      ? `${fmtBytes(res.output_size)} · ${res.elapsed_sec} с · ${res.encoder.encoder_used}`
      : "";

    const qaRows = res?.qa?.checks
      ? res.qa.checks.map((c) => `
          <div class="qa-row">
            <strong><span class="qa-dot ${c.ok ? "" : "fail"}"></span>${esc(c.label)}</strong>
            <span>${esc(c.detail)}</span>
          </div>`).join("")
      : "";

    const animStyle = idx >= state.lastAnimatedCount ? `--idx:${Math.min(idx, 6)}` : "animation:none";

    return `
      <article class="job-card" data-id="${j.id}" data-status="${j.status}" style="${animStyle}">
        <div class="job-top">
          <div class="job-info">
            <div class="job-name" title="${esc(j.path)}">${esc(j.filename)}</div>
            <div class="job-meta-row">${metaParts.map(esc).join('<span class="meta-sep">·</span>')}</div>
          </div>
          <div class="job-right">
            ${showCheck ? `<span class="check-icon" aria-label="QA пройден"><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5l3 3 6-6.5"/></svg></span>` : ""}
            ${jobBadgeHtml(j)}
            ${actions}
          </div>
        </div>

        ${j.status === "processing" || j.status === "done" ? `
          <div class="prog-track ${j.status === "processing" ? "active" : ""}">
            <div class="prog-fill" style="transform:scaleX(${frac.toFixed(4)})"></div>
          </div>` : ""}

        <div class="job-foot">
          <span class="job-stage">${esc(j.stage || "")}</span>
          <span class="job-right-meta">${esc(rightMeta)}</span>
        </div>

        ${j.error ? `<p class="job-err">${esc(j.error)}</p>` : ""}

        ${res?.qa ? `
          <div class="qa-drawer ${isOpen ? "open" : ""}" data-qa-drawer="${j.id}">
            <div class="qa-drawer-inner">
              <div class="qa-list">${qaRows}</div>
            </div>
          </div>` : ""}
      </article>`;
  }

  function renderJobs(jobs) {
    state.jobs = jobs || [];
    const hasJobs = state.jobs.length > 0;
    $("#workspace").classList.toggle("has-jobs", hasJobs);
    $("#queue-section").hidden = !hasJobs;
    $("#queue-count").textContent = String(state.jobs.length);

    const queuedCount = state.jobs.filter((j) => j.status === "queued").length;
    const busy = state.jobs.some((j) => j.status === "processing");
    $("#start-btn").disabled = queuedCount === 0 || busy;
    $("#start-label").textContent = busy
      ? "Обработка…"
      : queuedCount > 1
      ? `Обработать (${queuedCount})`
      : "Обработать";

    $("#queue-list").innerHTML = state.jobs.map((j, i) => renderJobCard(j, i)).join("");
    state.lastAnimatedCount = state.jobs.length;
  }

  function patchProgress(id, p) {
    const j = state.jobs.find((x) => x.id === id);
    if (j) {
      j.stage = p.stage;
      j.percent = p.percent;
      j.fps = p.fps;
      j.speed = p.speed;
      j.eta_sec = p.eta_sec;
    }
    const card = document.querySelector(`.job-card[data-id="${id}"]`);
    if (!card) return;
    const fill = card.querySelector(".prog-fill");
    if (fill) fill.style.transform = `scaleX(${Math.max(0, Math.min(1, (p.percent || 0) / 100)).toFixed(4)})`;
    const st = card.querySelector(".job-stage");
    if (st) st.textContent = p.stage || "";
    const rm = card.querySelector(".job-right-meta");
    if (rm) {
      const eta = p.eta_sec != null && p.eta_sec > 0 ? ` · ~${p.eta_sec} с` : "";
      const spd = p.speed ? ` · ${p.speed}` : "";
      const fps = p.fps > 0 ? ` · ${p.fps} fps` : "";
      rm.textContent = `${(p.percent || 0).toFixed(0)}%${fps}${spd}${eta}`;
    }
  }

  function setDrawerOpen(open) {
    const btn = $("#open-settings-btn");
    const drawer = $("#settings-drawer");
    btn.setAttribute("aria-expanded", String(open));
    drawer.setAttribute("aria-hidden", String(!open));
    drawer.classList.toggle("open", open);
  }

  // Receive events pushed from Rust
  window.__tmEvent = (evt) => {
    if (!evt || typeof evt !== "object") return;
    switch (evt.type) {
      case "init": {
        state.caps = evt.capabilities || {};
        $("#version-tag").textContent = `v${evt.version || "2.0"}`;
        const gpu = state.caps.gpu_name || "CPU";
        const nv = state.caps.nvenc_ok ? " · NVENC" : "";
        $("#gpu-label").textContent = `${gpu}${nv}`;
        applySettings(evt.settings || {});
        renderJobs(evt.jobs || []);
        break;
      }
      case "settings":
        applySettings(evt.settings || {});
        break;
      case "jobs":
        renderJobs(evt.jobs || []);
        break;
      case "progress":
        patchProgress(evt.id, evt.progress || {});
        break;
      case "drag":
        $("#dropzone").classList.toggle("drag-over", Boolean(evt.active));
        break;
    }
  };

  function bindEvents() {
    $("#open-settings-btn").addEventListener("click", () => {
      const isOpen = $("#settings-drawer").classList.contains("open");
      setDrawerOpen(!isOpen);
    });

    $$("#engine-segmented .seg-btn").forEach((btn) => {
      btn.addEventListener("click", () => {
        updateSegThumb(btn.dataset.engine);
        patchSettings({ engine: btn.dataset.engine });
      });
    });

    $("#crf-slider").addEventListener("input", (e) => { $("#crf-val").textContent = e.target.value; });
    $("#crf-slider").addEventListener("change", (e) => patchSettings({ crf: Number(e.target.value) }));

    $("#bitrate-slider").addEventListener("input", (e) => { $("#bitrate-val").textContent = `${e.target.value} Мбит/с`; });
    $("#bitrate-slider").addEventListener("change", (e) => patchSettings({ max_bitrate_mbps: Number(e.target.value) }));

    $("#preset-select").addEventListener("change", (e) => patchSettings({ x264_preset: e.target.value }));
    $("#audio-select").addEventListener("change", (e) => patchSettings({ audio_bitrate_kbps: Number(e.target.value) }));
    $("#res-select").addEventListener("change", (e) => patchSettings({ resolution_policy: e.target.value }));
    $("#fps-select").addEventListener("change", (e) => patchSettings({ fps_policy: e.target.value }));

    $("#opt-bt709").addEventListener("change", (e) => patchSettings({ force_bt709: e.target.checked }));
    $("#opt-deband").addEventListener("change", (e) => patchSettings({ deband: e.target.checked }));
    $("#opt-cas").addEventListener("change", (e) => {
      $("#cas-sub").hidden = !e.target.checked;
      patchSettings({ cas_enabled: e.target.checked });
    });
    $("#cas-slider").addEventListener("input", (e) => { $("#cas-val").textContent = Number(e.target.value).toFixed(2); });
    $("#cas-slider").addEventListener("change", (e) => patchSettings({ cas_strength: Number(e.target.value) }));
    $("#opt-loudnorm").addEventListener("change", (e) => patchSettings({ loudnorm: e.target.checked }));
    $("#opt-strip").addEventListener("change", (e) => patchSettings({ strip_metadata: e.target.checked }));

    $("#pick-folder-btn").addEventListener("click", () => send("pick_folder"));
    $("#reset-folder-btn").addEventListener("click", () => patchSettings({ output_dir: "" }));

    const pickFiles = () => send("pick_files");
    $("#pick-files-btn").addEventListener("click", (e) => { e.stopPropagation(); pickFiles(); });
    $("#dropzone").addEventListener("click", pickFiles);
    $("#dropzone").addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") { e.preventDefault(); pickFiles(); }
    });

    $("#start-btn").addEventListener("click", () => send("start"));
    $("#clear-btn").addEventListener("click", () => send("clear"));

    $("#queue-list").addEventListener("click", (e) => {
      const qaBtn = e.target.closest("[data-toggle-qa]");
      if (qaBtn) {
        const id = qaBtn.dataset.toggleQa;
        const drawer = document.querySelector(`[data-qa-drawer="${id}"]`);
        if (state.openQa.has(id)) {
          state.openQa.delete(id);
          drawer?.classList.remove("open");
          qaBtn.textContent = "Отчёт QA";
        } else {
          state.openQa.add(id);
          drawer?.classList.add("open");
          qaBtn.textContent = "Скрыть QA";
        }
        return;
      }
      const revBtn = e.target.closest("[data-reveal]");
      if (revBtn) return send("reveal", { path: revBtn.dataset.reveal });
      const canBtn = e.target.closest("[data-cancel]");
      if (canBtn) return send("cancel", { id: canBtn.dataset.cancel });
      const delBtn = e.target.closest("[data-del]");
      if (delBtn) {
        state.openQa.delete(delBtn.dataset.del);
        return send("remove", { id: delBtn.dataset.del });
      }
    });

    // Keyboard shortcuts
    window.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "o") {
        e.preventDefault();
        pickFiles();
      } else if (e.key === "Escape") {
        setDrawerOpen(false);
      } else if (e.key === "Enter" && document.activeElement === document.body) {
        if (!$("#start-btn").disabled) send("start");
      }
    });

    // Prevent webview default navigation on dragover/drop
    window.addEventListener("dragover", (e) => e.preventDefault());
    window.addEventListener("drop", (e) => e.preventDefault());
  }

  bindEvents();
  send("ready");
})();
