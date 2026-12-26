/**
 * MTool-Style Universal In-Game Live Cheat Overlay & Bridge
 * Supports: RPG Maker MV, RPG Maker MZ, TyranoScript (NW.js / Web)
 * Hotkeys: F10 or Ctrl+M to toggle panel
 */
(function () {
  if (window.__MTOOL_CHEAT_LOADED__) return;
  window.__MTOOL_CHEAT_LOADED__ = true;

  const state = {
    visible: false,
    activeTab: "quick",
    godMode: false,
    noClip: false,
    noEncounter: false,
    speedMult: 1,
    expMult: 1,
    goldMult: 1,
    lastCmd: "",
    varFilter: "",
    swFilter: "",
    itemFilter: "",
    itemCat: "items",
  };

  function escHtml(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function bindSearchInput(id, onVal) {
    const sInp = document.getElementById(id);
    if (!sInp) return;
    sInp.oninput = () => {
      onVal(sInp.value);
      renderBody();
      const el = document.getElementById(id);
      if (el) {
        el.focus();
        el.setSelectionRange(el.value.length, el.value.length);
      }
    };
  }

  function getEngine() {
    if (window.$gameParty && window.$dataSystem) {
      return window.Utils && window.Utils.RPGMAKER_NAME === "MZ" ? "RMMZ" : "RMMV";
    }
    if (window.tyrano && window.tyrano.plugin && window.tyrano.plugin.kag) {
      return "TYRANO";
    }
    return "WAITING";
  }

  // Stop keyboard events inside our cheat inputs from triggering game movement
  function stopGameInput(el) {
    ["keydown", "keyup", "keypress", "mousedown", "mouseup", "click", "wheel"].forEach((evt) => {
      el.addEventListener(evt, (e) => e.stopPropagation());
    });
  }

  function createUI() {
    const style = document.createElement("style");
    style.textContent = `
      #mtool-fab {
        position: fixed; top: 8px; right: 8px; z-index: 999999;
        background: rgba(20, 24, 36, 0.92); color: #58a6ff;
        border: 1px solid #30363d; border-radius: 6px;
        padding: 5px 10px; font: bold 12px "Microsoft JhengHei", sans-serif;
        cursor: pointer; user-select: none; box-shadow: 0 2px 10px rgba(0,0,0,0.6);
        opacity: 0; pointer-events: none; transition: opacity 0.18s ease, background 0.15s ease;
      }
      #mtool-fab.visible { opacity: 1; pointer-events: auto; }
      #mtool-fab:hover { background: #1f6feb; color: #fff; }
      #mtool-panel {
        position: fixed; top: 42px; right: 12px; width: 460px; max-height: 82vh;
        z-index: 999998; background: rgba(15, 18, 28, 0.95); color: #e6edf3;
        border: 1px solid #388bfd; border-radius: 8px;
        font: 13px "Microsoft JhengHei", "Segoe UI", sans-serif;
        display: none; flex-direction: column; box-shadow: 0 8px 28px rgba(0,0,0,0.85);
      }
      #mtool-header {
        padding: 8px 12px; background: #161b22; border-bottom: 1px solid #30363d;
        display: flex; justify-content: space-between; align-items: center; border-radius: 8px 8px 0 0;
      }
      #mtool-tabs {
        display: flex; background: #0d1117; border-bottom: 1px solid #30363d;
      }
      .mtool-tab {
        flex: 1; text-align: center; padding: 7px 4px; cursor: pointer;
        color: #8b949e; font-weight: bold; border-bottom: 2px solid transparent;
      }
      .mtool-tab.active { color: #58a6ff; border-bottom-color: #58a6ff; background: #161b22; }
      #mtool-body { padding: 10px 12px; overflow-y: auto; flex: 1; max-height: 68vh; }
      .mtool-row { display: flex; align-items: center; justify-content: space-between; margin-bottom: 7px; gap: 6px; }
      .mtool-btn {
        background: #238636; color: #fff; border: none; border-radius: 4px;
        padding: 5px 10px; cursor: pointer; font: 12px "Microsoft JhengHei", sans-serif;
      }
      .mtool-btn:hover { background: #2ea043; }
      .mtool-btn.blue { background: #1f6feb; }
      .mtool-btn.blue:hover { background: #388bfd; }
      .mtool-btn.warn { background: #d29922; }
      .mtool-btn.danger { background: #da3633; }
      .mtool-input {
        background: #0d1117; color: #fff; border: 1px solid #30363d;
        border-radius: 4px; padding: 4px 7px; width: 110px; font: 12px monospace;
      }
      .mtool-search { width: 100%; margin-bottom: 8px; box-sizing: border-box; }
      .mtool-list { max-height: 46vh; overflow-y: auto; border: 1px solid #21262d; border-radius: 4px; padding: 4px; }
      .mtool-item {
        display: flex; align-items: center; justify-content: space-between;
        padding: 4px 6px; border-bottom: 1px solid #161b22; font-size: 12px;
      }
      .mtool-item:hover { background: #161b22; }
      .mtool-badge { font-size: 11px; padding: 2px 6px; border-radius: 4px; background: #30363d; color: #79c0ff; }
    `;
    document.head.appendChild(style);

    const fab = document.createElement("div");
    fab.id = "mtool-fab";
    fab.textContent = "🛠 修改器 (F10)";
    fab.onclick = togglePanel;
    stopGameInput(fab);
    document.body.appendChild(fab);

    const panel = document.createElement("div");
    panel.id = "mtool-panel";
    panel.innerHTML = `
      <div id="mtool-header">
        <span>⚡ <b>HGame 通用即時數據修改器</b> <span id="mtool-eng-badge" class="mtool-badge">偵測中</span></span>
        <button class="mtool-btn danger" id="mtool-close-btn" style="padding:2px 8px;">✕</button>
      </div>
      <div id="mtool-tabs">
        <div class="mtool-tab active" data-tab="quick">常用作弊</div>
        <div class="mtool-tab" data-tab="actors">角色屬性</div>
        <div class="mtool-tab" data-tab="items">道具刷取</div>
        <div class="mtool-tab" data-tab="vars">變數修改</div>
        <div class="mtool-tab" data-tab="switches">開關/CG</div>
      </div>
      <div id="mtool-body"></div>
    `;
    stopGameInput(panel);
    document.body.appendChild(panel);

    document.getElementById("mtool-close-btn").onclick = togglePanel;
    panel.querySelectorAll(".mtool-tab").forEach((tab) => {
      tab.onclick = () => {
        panel.querySelectorAll(".mtool-tab").forEach((t) => t.classList.remove("active"));
        tab.classList.add("active");
        state.activeTab = tab.dataset.tab;
        renderBody();
      };
    });

    // Show floating toggle button only when mouse moves to top-right corner (or panel is open)
    let hideTimer = null;
    window.addEventListener("mousemove", (e) => {
      const inCorner = e.clientX >= window.innerWidth - 150 && e.clientY <= 52;
      if (inCorner || state.visible) {
        if (hideTimer) { clearTimeout(hideTimer); hideTimer = null; }
        fab.classList.add("visible");
      } else if (!hideTimer) {
        hideTimer = setTimeout(() => {
          hideTimer = null;
          if (!state.visible) fab.classList.remove("visible");
        }, 350);
      }
    }, true);
  }

  function togglePanel() {
    const panel = document.getElementById("mtool-panel");
    const fab = document.getElementById("mtool-fab");
    if (!panel) return;
    state.visible = !state.visible;
    panel.style.display = state.visible ? "flex" : "none";
    if (fab) {
      if (state.visible) fab.classList.add("visible");
      else fab.classList.remove("visible");
    }
    if (state.visible) renderBody();
  }

  function renderBody() {
    const body = document.getElementById("mtool-body");
    const badge = document.getElementById("mtool-eng-badge");
    if (!body) return;
    const eng = getEngine();
    if (badge) badge.textContent = eng;

    if (eng === "WAITING") {
      body.innerHTML = `<div style="padding:16px;color:#8b949e;">請先進入遊戲標題或讀取存檔後再操作即時數據...</div>`;
      return;
    }

    if (eng === "TYRANO") {
      renderTyrano(body);
      return;
    }

    if (state.activeTab === "quick") renderQuickRM(body);
    else if (state.activeTab === "actors") renderActorsRM(body);
    else if (state.activeTab === "items") renderItemsRM(body);
    else if (state.activeTab === "vars") renderVarsRM(body);
    else if (state.activeTab === "switches") renderSwitchesRM(body);
  }

  function renderQuickRM(body) {
    const gold = window.$gameParty ? window.$gameParty._gold : 0;
    const mapId = window.$gameMap ? window.$gameMap._mapId : 0;
    const px = window.$gamePlayer ? window.$gamePlayer._x : 0;
    const py = window.$gamePlayer ? window.$gamePlayer._y : 0;

    body.innerHTML = `
      <div class="mtool-row">
        <span>💰 當前金錢 (Gold):</span>
        <div>
          <input type="number" class="mtool-input" id="mt-gold-inp" value="${gold}">
          <button class="mtool-btn" id="mt-gold-set">設定</button>
          <button class="mtool-btn blue" id="mt-gold-max">999萬</button>
        </div>
      </div>
      <hr style="border-color:#21262d">
      <div class="mtool-row">
        <span>🛡️ 無敵鎖血鎖魔 (God Mode):</span>
        <button class="mtool-btn ${state.godMode ? "danger" : "blue"}" id="mt-god-btn">${state.godMode ? "已開啟 (點擊關閉)" : "開啟無敵鎖血"}</button>
      </div>
      <div class="mtool-row">
        <span>👻 穿牆模式 (No-Clip):</span>
        <button class="mtool-btn ${state.noClip ? "danger" : "blue"}" id="mt-noclip-btn">${state.noClip ? "已開啟 (點擊關閉)" : "開啟穿牆"}</button>
      </div>
      <div class="mtool-row">
        <span>🚫 零遇敵模式 (No Encounter):</span>
        <button class="mtool-btn ${state.noEncounter ? "danger" : "blue"}" id="mt-noenc-btn">${state.noEncounter ? "已開啟 (點擊關閉)" : "關閉隨機遇敵"}</button>
      </div>
      <div class="mtool-row">
        <span>⚡ 遊戲加速倍率 (${state.speedMult}x):</span>
        <div>
          ${[1, 2, 3, 5, 10].map((s) => `<button class="mtool-btn ${state.speedMult === s ? "warn" : "blue"}" data-spd="${s}" style="margin-left:2px;">${s}x</button>`).join("")}
        </div>
      </div>
      <div class="mtool-row">
        <span>📈 經驗倍率 (${state.expMult}x):</span>
        <div>
          ${[1, 2, 5, 10, 50].map((m) => `<button class="mtool-btn ${state.expMult === m ? "warn" : "blue"}" data-expm="${m}" style="margin-left:2px;">${m}x</button>`).join("")}
          <input type="number" step="0.5" min="0" class="mtool-input" id="mt-exp-inp" value="${state.expMult}" style="width:52px;margin-left:4px;">
          <button class="mtool-btn" id="mt-exp-set">改</button>
        </div>
      </div>
      <div class="mtool-row">
        <span>🪙 金錢倍率 (${state.goldMult}x):</span>
        <div>
          ${[1, 2, 5, 10, 50].map((m) => `<button class="mtool-btn ${state.goldMult === m ? "warn" : "blue"}" data-goldm="${m}" style="margin-left:2px;">${m}x</button>`).join("")}
          <input type="number" step="0.5" min="0" class="mtool-input" id="mt-goldm-inp" value="${state.goldMult}" style="width:52px;margin-left:4px;">
          <button class="mtool-btn" id="mt-goldm-set">改</button>
        </div>
      </div>
      <hr style="border-color:#21262d">
      <div class="mtool-row">
        <span>⚔️ 戰鬥與實用快捷:</span>
        <div>
          <button class="mtool-btn danger" id="mt-killall-btn">秒殺敵人</button>
          <button class="mtool-btn" id="mt-heal-btn">全隊滿血魔</button>
          <button class="mtool-btn blue" id="mt-save-btn">隨時存檔</button>
        </div>
      </div>
      <div class="mtool-row">
        <span>📍 座標 (Map ${mapId}: ${px}, ${py}):</span>
        <div>
          <button class="mtool-btn blue" id="mt-unlock-cg-btn">一鍵全開回想/CG開關</button>
        </div>
      </div>
    `;

    document.getElementById("mt-gold-set").onclick = () => {
      const v = parseInt(document.getElementById("mt-gold-inp").value || "0", 10);
      if (window.$gameParty) window.$gameParty._gold = Math.max(0, v);
      renderBody();
    };
    document.getElementById("mt-gold-max").onclick = () => {
      if (window.$gameParty) window.$gameParty._gold = 9999999;
      renderBody();
    };
    document.getElementById("mt-god-btn").onclick = () => {
      state.godMode = !state.godMode;
      renderBody();
    };
    document.getElementById("mt-noclip-btn").onclick = () => {
      state.noClip = !state.noClip;
      if (window.$gamePlayer) window.$gamePlayer._through = state.noClip;
      renderBody();
    };
    document.getElementById("mt-noenc-btn").onclick = () => {
      state.noEncounter = !state.noEncounter;
      renderBody();
    };
    body.querySelectorAll("[data-spd]").forEach((btn) => {
      btn.onclick = () => {
        state.speedMult = parseInt(btn.dataset.spd, 10);
        renderBody();
      };
    });
    body.querySelectorAll("[data-expm]").forEach((btn) => {
      btn.onclick = () => {
        state.expMult = parseFloat(btn.dataset.expm);
        renderBody();
      };
    });
    document.getElementById("mt-exp-set").onclick = () => {
      const v = parseFloat(document.getElementById("mt-exp-inp").value || "1");
      if (!isNaN(v) && v >= 0) state.expMult = v;
      renderBody();
    };
    body.querySelectorAll("[data-goldm]").forEach((btn) => {
      btn.onclick = () => {
        state.goldMult = parseFloat(btn.dataset.goldm);
        renderBody();
      };
    });
    document.getElementById("mt-goldm-set").onclick = () => {
      const v = parseFloat(document.getElementById("mt-goldm-inp").value || "1");
      if (!isNaN(v) && v >= 0) state.goldMult = v;
      renderBody();
    };
    document.getElementById("mt-heal-btn").onclick = () => {
      if (window.$gameParty) {
        window.$gameParty.members().forEach((a) => a.recoverAll());
      }
    };
    document.getElementById("mt-killall-btn").onclick = () => {
      if (window.$gameTroop && window.$gameTroop.members && window.$gameParty && window.$gameParty.inBattle()) {
        window.$gameTroop.members().forEach((e) => {
          e.addNewState(e.deathStateId());
          e.setHp(0);
        });
        if (window.BattleManager) window.BattleManager.processVictory();
      } else {
        showToast("僅可在戰鬥中使用一鍵秒殺");
      }
    };
    document.getElementById("mt-save-btn").onclick = () => {
      if (window.SceneManager && window.Scene_Save) {
        window.SceneManager.push(window.Scene_Save);
        togglePanel();
      }
    };
    document.getElementById("mt-unlock-cg-btn").onclick = () => {
      if (window.$dataSystem && window.$gameSwitches) {
        for (let i = 1; i < window.$dataSystem.switches.length; i++) {
          const name = (window.$dataSystem.switches[i] || "").toLowerCase();
          if (name.includes("cg") || name.includes("回想") || name.includes("clear") || name.includes("解放") || name.includes("全開") || name.includes("ev") || name.includes("scene")) {
            window.$gameSwitches.setValue(i, true);
          }
        }
        alert("已自動開啟所有回想/CG/事件相關開關！");
      }
    };
  }

  function renderActorsRM(body) {
    if (!window.$gameActors || !window.$dataActors) {
      body.innerHTML = "尚未載入角色資料";
      return;
    }
    const members = window.$gameParty ? window.$gameParty.allMembers() : [];
    let html = `
      <div class="mtool-row">
        <span>全隊快捷強化:</span>
        <button class="mtool-btn" id="mt-max-party">全隊 Lv99 + 屬性 +9999</button>
      </div>
      <div class="mtool-list">
    `;
    members.forEach((act) => {
      const id = act.actorId();
      html += `
        <div class="mtool-item" style="flex-direction:column;align-items:stretch;gap:4px;">
          <div style="display:flex;justify-content:space-between;">
            <b>#${id} ${act.name()} (Lv.${act.level})</b>
            <span>HP:${act.hp}/${act.mhp} MP:${act.mp}/${act.mmp}</span>
          </div>
          <div style="display:flex;gap:4px;flex-wrap:wrap;align-items:center;">
            <span>HP上限:</span>
            <input type="number" class="mtool-input" style="width:68px;" data-act-mhp="${id}" value="${act.mhp}">
            <span>MP上限:</span>
            <input type="number" class="mtool-input" style="width:68px;" data-act-mmp="${id}" value="${act.mmp}">
            <button class="mtool-btn" data-act="${id}" data-op="setmax">同步改上限+補滿</button>
          </div>
          <div style="display:flex;gap:4px;flex-wrap:wrap;">
            <button class="mtool-btn blue" data-act="${id}" data-op="lv10">等級+10</button>
            <button class="mtool-btn" data-act="${id}" data-op="stat500">全屬性+500</button>
            <button class="mtool-btn warn" data-act="${id}" data-op="heal">滿血魔</button>
          </div>
        </div>
      `;
    });
    html += `</div>`;
    body.innerHTML = html;

    document.getElementById("mt-max-party").onclick = () => {
      members.forEach((act) => {
        while (act.level < act.maxLevel()) act.levelUp();
        for (let p = 0; p < 8; p++) act.addParam(p, 9999);
        act.recoverAll();
      });
      renderBody();
    };
    body.querySelectorAll("[data-act]").forEach((btn) => {
      btn.onclick = () => {
        const id = parseInt(btn.dataset.act, 10);
        const op = btn.dataset.op;
        const act = window.$gameActors.actor(id);
        if (!act) return;
        if (op === "setmax") {
          const mhpInp = body.querySelector(`[data-act-mhp="${id}"]`);
          const mmpInp = body.querySelector(`[data-act-mmp="${id}"]`);
          const tMhp = parseInt((mhpInp && mhpInp.value) || act.mhp, 10);
          const tMmp = parseInt((mmpInp && mmpInp.value) || act.mmp, 10);
          if (!isNaN(tMhp) && tMhp >= 1) {
            act.addParam(0, tMhp - act.mhp);
            act.setHp(tMhp);
          }
          if (!isNaN(tMmp) && tMmp >= 0) {
            act.addParam(1, tMmp - act.mmp);
            act.setMp(tMmp);
          }
        } else if (op === "lv10") {
          for (let i = 0; i < 10 && act.level < act.maxLevel(); i++) act.levelUp();
          act.recoverAll();
        } else if (op === "stat500") {
          for (let p = 0; p < 8; p++) act.addParam(p, 500);
          act.recoverAll();
        } else if (op === "heal") {
          act.recoverAll();
        }
        renderBody();
      };
    });
  }

  function renderItemsRM(body) {
    const dbMap = {
      items: window.$dataItems || [],
      weapons: window.$dataWeapons || [],
      armors: window.$dataArmors || [],
    };
    const list = dbMap[state.itemCat] || [];
    const kw = state.itemFilter.toLowerCase();

    let html = `
      <div class="mtool-row">
        <div>
          <button class="mtool-btn ${state.itemCat === "items" ? "" : "blue"}" data-icat="items">道具</button>
          <button class="mtool-btn ${state.itemCat === "weapons" ? "" : "blue"}" data-icat="weapons">武器</button>
          <button class="mtool-btn ${state.itemCat === "armors" ? "" : "blue"}" data-icat="armors">防具</button>
        </div>
        <button class="mtool-btn warn" id="mt-all-items">全類別x99</button>
      </div>
      <input class="mtool-input mtool-search" id="mt-item-search" placeholder="搜尋道具名稱..." value="${escHtml(state.itemFilter)}">
      <div class="mtool-list">
    `;

    let shown = 0;
    for (let i = 1; i < list.length && shown < 120; i++) {
      const it = list[i];
      if (!it || !it.name) continue;
      if (kw && !it.name.toLowerCase().includes(kw) && !String(i).includes(kw)) continue;
      const cur = window.$gameParty ? window.$gameParty.numItems(it) : 0;
      html += `
        <div class="mtool-item">
          <span>#${i} ${escHtml(it.name)} <b style="color:#58a6ff;">(x${cur})</b></span>
          <div>
            <button class="mtool-btn" data-iid="${i}" data-add="10">+10</button>
            <button class="mtool-btn blue" data-iid="${i}" data-add="99">+99</button>
          </div>
        </div>
      `;
      shown++;
    }
    html += `</div>`;
    body.innerHTML = html;

    body.querySelectorAll("[data-icat]").forEach((b) => {
      b.onclick = () => {
        state.itemCat = b.dataset.icat;
        renderBody();
      };
    });
    bindSearchInput("mt-item-search", (v) => { state.itemFilter = v; });
    document.getElementById("mt-all-items").onclick = () => {
      list.forEach((it) => {
        if (it && it.name && !it.name.startsWith("-")) {
          window.$gameParty.gainItem(it, 99);
        }
      });
      renderBody();
    };
    body.querySelectorAll("[data-iid]").forEach((b) => {
      b.onclick = () => {
        const it = list[parseInt(b.dataset.iid, 10)];
        if (it && window.$gameParty) {
          window.$gameParty.gainItem(it, parseInt(b.dataset.add, 10));
          renderBody();
        }
      };
    });
  }

  function renderVarsRM(body) {
    const names = (window.$dataSystem && window.$dataSystem.variables) || [];
    const kw = state.varFilter.toLowerCase();
    let html = `
      <input class="mtool-input mtool-search" id="mt-var-search" placeholder="搜尋變數編號、名稱或當前數值..." value="${escHtml(state.varFilter)}">
      <div class="mtool-list">
    `;
    let shown = 0;
    for (let i = 1; i < names.length && shown < 150; i++) {
      const name = names[i] || `變數 #${i}`;
      const val = window.$gameVariables ? window.$gameVariables.value(i) : 0;
      if (!names[i] && !val) continue;
      if (kw && !name.toLowerCase().includes(kw) && !String(i).includes(kw) && !String(val).includes(kw)) continue;
      html += `
        <div class="mtool-item">
          <span style="max-width:220px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${escHtml(name)}">#${i} ${escHtml(name)}</span>
          <div>
            <input class="mtool-input" style="width:75px;" data-vinp="${i}" value="${escHtml(val)}">
            <button class="mtool-btn" data-vset="${i}">改</button>
          </div>
        </div>
      `;
      shown++;
    }
    html += `</div>`;
    body.innerHTML = html;

    bindSearchInput("mt-var-search", (v) => { state.varFilter = v; });
    body.querySelectorAll("[data-vset]").forEach((btn) => {
      btn.onclick = () => {
        const vid = parseInt(btn.dataset.vset, 10);
        const inp = body.querySelector(`[data-vinp="${vid}"]`);
        if (!inp || !window.$gameVariables) return;
        const raw = inp.value;
        const trimmed = raw.trim();
        const num = trimmed === "" ? NaN : Number(trimmed);
        window.$gameVariables.setValue(vid, isNaN(num) ? raw : num);
        renderBody();
      };
    });
  }

  function renderSwitchesRM(body) {
    const names = (window.$dataSystem && window.$dataSystem.switches) || [];
    const kw = state.swFilter.toLowerCase();
    let html = `
      <div class="mtool-row">
        <input class="mtool-input mtool-search" style="margin-bottom:0;" id="mt-sw-search" placeholder="搜尋開關編號或名稱..." value="${escHtml(state.swFilter)}">
        <button class="mtool-btn warn" id="mt-sw-all-on" style="white-space:nowrap;">篩選全ON</button>
      </div>
      <div class="mtool-list" style="margin-top:6px;">
    `;
    let shown = 0;
    const matchedIds = [];
    for (let i = 1; i < names.length; i++) {
      const name = names[i] || `開關 #${i}`;
      const val = window.$gameSwitches ? window.$gameSwitches.value(i) : false;
      if (!names[i] && !val) continue;
      if (kw && !name.toLowerCase().includes(kw) && !String(i).includes(kw)) continue;
      matchedIds.push(i);
      if (shown < 150) {
        html += `
          <div class="mtool-item">
            <span style="max-width:280px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${escHtml(name)}">#${i} ${escHtml(name)}</span>
            <button class="mtool-btn ${val ? "" : "danger"}" data-sw="${i}">${val ? "ON" : "OFF"}</button>
          </div>
        `;
        shown++;
      }
    }
    html += `</div>`;
    body.innerHTML = html;

    bindSearchInput("mt-sw-search", (v) => { state.swFilter = v; });
    document.getElementById("mt-sw-all-on").onclick = () => {
      matchedIds.forEach((id) => window.$gameSwitches.setValue(id, true));
      renderBody();
    };
    body.querySelectorAll("[data-sw]").forEach((btn) => {
      btn.onclick = () => {
        const sid = parseInt(btn.dataset.sw, 10);
        const cur = window.$gameSwitches.value(sid);
        window.$gameSwitches.setValue(sid, !cur);
        renderBody();
      };
    });
  }

  function renderTyrano(body) {
    const kag = window.tyrano.plugin.kag;
    const f = (kag && kag.stat && kag.stat.f) || {};
    const sf = (kag && kag.variable && kag.variable.sf) || {};
    const targetObj = state.activeTab === "switches" ? sf : f;
    const kw = state.varFilter.toLowerCase();

    let html = `
      <div class="mtool-row">
        <button class="mtool-btn" id="mt-ty-max">一鍵滿金錢/好感/行動次數/全解鎖</button>
      </div>
      <input class="mtool-input mtool-search" id="mt-ty-search" placeholder="搜尋 Tyrano 變數 (f.* / sf.*)..." value="${escHtml(state.varFilter)}">
      <div class="mtool-list">
    `;
    Object.keys(targetObj).sort().forEach((k, idx) => {
      if (kw && !k.toLowerCase().includes(kw) && !String(targetObj[k]).includes(kw)) return;
      html += `
        <div class="mtool-item">
          <span>${state.activeTab === "switches" ? "sf." : "f."}${escHtml(k)}</span>
          <div>
            <input class="mtool-input" style="width:90px;" data-tk="${idx}" value="${escHtml(targetObj[k])}">
            <button class="mtool-btn" data-tset="${idx}" data-tname="${escHtml(k)}">改</button>
          </div>
        </div>
      `;
    });
    html += `</div>`;
    body.innerHTML = html;

    document.getElementById("mt-ty-max").onclick = () => {
      f.money = 9999999;
      f.spendmoney = 500000;
      f.love = 9999;
      f.stamp = 99;
      f.act = 0;
      f.level = 10;
      f.nanalv = 3;
      f.h_level = 3;
      f.patched = 1;
      f.chaosmodeflg = 1;
      renderBody();
    };
    bindSearchInput("mt-ty-search", (v) => { state.varFilter = v; });
    body.querySelectorAll("[data-tset]").forEach((btn) => {
      btn.onclick = () => {
        const idx = btn.dataset.tset;
        const k = btn.dataset.tname;
        const inp = body.querySelector(`[data-tk="${idx}"]`);
        if (!inp || k == null) return;
        const raw = inp.value;
        const trimmed = raw.trim();
        const num = trimmed === "" ? NaN : Number(trimmed);
        targetObj[k] = isNaN(num) ? raw : num;
        renderBody();
      };
    });
  }

  // Frame loop for God Mode, No-Clip, No-Encounter, and Speed Hack
  setInterval(() => {
    if (state.godMode && window.$gameParty && window.$gameParty.members) {
      window.$gameParty.members().forEach((a) => {
        if (a.hp < a.mhp) a.setHp(a.mhp);
        if (a.mp < a.mmp) a.setMp(a.mmp);
      });
    }
    if (state.noClip && window.$gamePlayer) {
      window.$gamePlayer._through = true;
    }
    if (state.noEncounter && window.$gamePlayer) {
      window.$gamePlayer._encounterCount = 999999;
    }
  }, 150);

  // Speed hack + EXP/Gold multiplier hooks
  const hookInterval = setInterval(() => {
    if (window.SceneManager && window.SceneManager.updateScene && !window.SceneManager.__mtoolHooked) {
      window.SceneManager.__mtoolHooked = true;
      const origUpdateScene = window.SceneManager.updateScene;
      window.SceneManager.updateScene = function () {
        const mult = Math.max(1, state.speedMult || 1);
        for (let i = 0; i < mult; i++) {
          origUpdateScene.call(this);
        }
      };
    }
    if (window.Game_Party && window.Game_Party.prototype.gainGold && !window.Game_Party.prototype.__mtoolGoldHooked) {
      window.Game_Party.prototype.__mtoolGoldHooked = true;
      const origGainGold = window.Game_Party.prototype.gainGold;
      window.Game_Party.prototype.gainGold = function (amount) {
        if (amount > 0 && state.goldMult !== 1) {
          amount = Math.round(amount * state.goldMult);
        }
        return origGainGold.call(this, amount);
      };
    }
    if (window.Game_Actor && window.Game_Actor.prototype.gainExp && !window.Game_Actor.prototype.__mtoolExpHooked) {
      window.Game_Actor.prototype.__mtoolExpHooked = true;
      const origGainExp = window.Game_Actor.prototype.gainExp;
      window.Game_Actor.prototype.gainExp = function (exp) {
        if (exp > 0 && state.expMult !== 1) {
          exp = Math.round(exp * state.expMult);
        }
        return origGainExp.call(this, exp);
      };
    }
    if (
      window.SceneManager && window.SceneManager.__mtoolHooked &&
      window.Game_Party && window.Game_Party.prototype.__mtoolGoldHooked &&
      window.Game_Actor && window.Game_Actor.prototype.__mtoolExpHooked
    ) {
      clearInterval(hookInterval);
    }
  }, 500);

  // Global hotkeys: F10 or Ctrl+M
  window.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "F10" || (e.ctrlKey && e.key.toLowerCase() === "m")) {
        e.preventDefault();
        e.stopPropagation();
        togglePanel();
      }
    },
    true
  );

  function showToast(msg) {
    try {
      let t = document.getElementById("mtool-toast");
      if (!t) {
        t = document.createElement("div");
        t.id = "mtool-toast";
        t.style.cssText = "position:fixed;top:42px;right:12px;z-index:9999999;background:rgba(22,27,34,0.92);color:#3fb950;border:1px solid #2ea043;border-radius:6px;padding:6px 12px;font:bold 12px 'Microsoft JhengHei',sans-serif;pointer-events:none;transition:opacity 0.3s;";
        document.body.appendChild(t);
      }
      t.textContent = "⚡ " + msg;
      t.style.opacity = "1";
      clearTimeout(t._timer);
      t._timer = setTimeout(() => { t.style.opacity = "0"; }, 2200);
    } catch (_) {}
  }

  // Local file bridge for External Cheat GUI (if running in NW.js)
  try {
    if (typeof require === "function") {
      const fs = require("fs");
      const path = require("path");
      let bridgeDir = process.cwd();
      try {
        let loc = decodeURIComponent(window.location.pathname || "");
        if (/^\/[A-Za-z]:/.test(loc)) loc = loc.slice(1);
        if (loc) {
          let htmlDir = path.dirname(loc);
          if (path.basename(htmlDir).toLowerCase() === "www") {
            htmlDir = path.dirname(htmlDir);
          }
          if (fs.existsSync(htmlDir)) bridgeDir = htmlDir;
        }
      } catch (_) {}

      const stateFile = path.join(bridgeDir, ".mtool_live_state.json");
      const stateTmp = stateFile + ".tmp";
      const writeStateAtomic = (obj) => {
        try {
          fs.writeFileSync(stateTmp, JSON.stringify(obj));
          try {
            fs.renameSync(stateTmp, stateFile);
          } catch (_) {
            try { fs.unlinkSync(stateFile); } catch (_) {}
            fs.renameSync(stateTmp, stateFile);
          }
        } catch (_) {}
      };

      setInterval(() => {
        const eng = getEngine();
        if (eng === "RMMV" || eng === "RMMZ") {
          try {
            const leader = window.$gameParty && window.$gameParty.leader ? window.$gameParty.leader() : null;
            writeStateAtomic({
              engine: eng,
              ts: Date.now(),
              gold: window.$gameParty ? window.$gameParty._gold : 0,
              mapId: window.$gameMap ? window.$gameMap._mapId : 0,
              leaderName: leader ? leader.name() : "",
              leaderLv: leader ? leader.level : 0,
              leaderHp: leader ? leader.hp : 0,
              leaderMhp: leader ? leader.mhp : 0,
              godMode: state.godMode,
              noClip: state.noClip,
              noEncounter: state.noEncounter,
              speedMult: state.speedMult,
              expMult: state.expMult,
              goldMult: state.goldMult,
              lastCmd: state.lastCmd,
            });
          } catch (_) {}
        } else if (eng === "TYRANO") {
          try {
            const f = (window.tyrano.plugin.kag.stat && window.tyrano.plugin.kag.stat.f) || {};
            writeStateAtomic({
              engine: "TyranoScript",
              ts: Date.now(),
              gold: f.money || 0,
              love: f.love || 0,
              day: f.day || 1,
              act: f.act || 0,
              lastCmd: state.lastCmd,
            });
          } catch (_) {}
        }

        // Wait until game objects finish booting so early commands are preserved
        if (eng === "WAITING") return;

        try {
          const cmdFiles = fs
            .readdirSync(bridgeDir)
            .filter((f) => /^\.mtool_live_cmd_\d+_\d+\.json$/.test(f))
            .sort();
          for (const fname of cmdFiles) {
            const cmdPath = path.join(bridgeDir, fname);
            const procPath = cmdPath + ".proc";
            try {
              fs.renameSync(cmdPath, procPath);
            } catch (_) {
              continue;
            }
            try {
              const cmd = JSON.parse(fs.readFileSync(procPath, "utf8"));
              let ack = cmd.action;
              if (cmd.action === "set_gold") {
                if (eng === "TYRANO") {
                  window.tyrano.plugin.kag.stat.f.money = cmd.value;
                } else if (window.$gameParty) {
                  window.$gameParty._gold = cmd.value;
                }
                ack = "金錢=" + cmd.value;
              }
              if (cmd.action === "set_exp_mult") {
                const v = Number(cmd.value);
                state.expMult = Number.isFinite(v) ? Math.max(0, v) : 1;
                ack = "經驗倍率=" + state.expMult + "x";
              }
              if (cmd.action === "set_gold_mult") {
                const v = Number(cmd.value);
                state.goldMult = Number.isFinite(v) ? Math.max(0, v) : 1;
                ack = "金錢倍率=" + state.goldMult + "x";
              }
              if (cmd.action === "set_speed") {
                const v = Number(cmd.value);
                state.speedMult = Number.isFinite(v) ? Math.max(1, Math.min(10, Math.round(v))) : 1;
                ack = "遊戲倍速=" + state.speedMult + "x";
              }
              if (cmd.action === "no_encounter") { state.noEncounter = !!cmd.value; ack = "關閉遇敵=" + (state.noEncounter ? "ON" : "OFF"); }
              if (cmd.action === "heal_all" && window.$gameParty && window.$gameParty.members) {
                window.$gameParty.members().forEach((a) => {
                  if (typeof a.setHp === "function") a.setHp(a.mhp);
                  if (typeof a.setMp === "function") a.setMp(a.mmp);
                  if (typeof a.clearStates === "function") a.clearStates();
                });
                ack = "全隊滿血滿魔";
              }
              if (cmd.action === "set_var" && window.$gameVariables) { window.$gameVariables.setValue(cmd.id, cmd.value); ack = "變數#" + cmd.id + "=" + cmd.value; }
              if (cmd.action === "set_switch" && window.$gameSwitches) { window.$gameSwitches.setValue(cmd.id, cmd.value); ack = "開關#" + cmd.id + "=" + cmd.value; }
              if (cmd.action === "god_mode") { state.godMode = !!cmd.value; ack = "無敵=" + (state.godMode ? "ON" : "OFF"); }
              if (cmd.action === "no_clip") {
                state.noClip = !!cmd.value;
                if (window.$gamePlayer) window.$gamePlayer._through = state.noClip;
                ack = "穿牆=" + (state.noClip ? "ON" : "OFF");
              }
              if (cmd.action === "all_items" && window.$gameParty) {
                const cnt = cmd.value || 99;
                [window.$dataItems, window.$dataWeapons, window.$dataArmors].forEach((db) => {
                  if (Array.isArray(db)) {
                    db.forEach((it) => { if (it && it.name && !it.name.startsWith("-")) window.$gameParty.gainItem(it, cnt); });
                  }
                });
                ack = "全道具/裝備x" + cnt;
              }
              state.lastCmd = ack;
              showToast(ack);
              if (state.visible) renderBody();
            } finally {
              try { fs.unlinkSync(procPath); } catch (_) {}
            }
          }
        } catch (_) {}
      }, 600);
    }
  } catch (_) {}

  if (document.readyState === "loading") {
    window.addEventListener("DOMContentLoaded", createUI);
  } else {
    createUI();
  }
})();
