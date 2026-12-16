"use strict";

// Compact navigation, a persistent desktop chat list and a phone drawer.
window.chatRail = (() => {
  const id = (key) => document.getElementById(key);
  const shell = id("workspace"), rail = id("rail"), search = id("room"), rows = id("room-list");
  const t = window.uiText, narrow = matchMedia("(max-width: 860px)");
  const shapes = {
    logs: "M5 3h14v18H5z M8 8h8 M8 12h8 M8 16h5",
    chat: "M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-9l-5 3v-3a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M7 9h10M7 13h6",
    book: "M12 6C9 4 5 4 2 5v14c3-1 7-1 10 1 3-2 7-2 10-1V5c-3-1-7-1-10 1v14",
    cube: "m12 2 9 5v10l-9 5-9-5V7z M3 7l9 5 9-5 M12 12v10 M7.5 4.5l9 5",
    signal: "M3 9a13 13 0 0 1 18 0 M6 12a9 9 0 0 1 12 0 M9 15a5 5 0 0 1 6 0 M11 19a1 1 0 1 0 2 0 1 1 0 0 0-2 0",
    puzzle: "M4 5h5a3 3 0 1 1 6 0h4v5a3 3 0 1 1 0 6v4h-5a3 3 0 1 0-6 0H4v-5a3 3 0 1 0 0-6z",
    archive: "M3 4h18v5H3z M5 9v11h14V9 M10 13h4",
    settings: "M9 4l1-2h4l1 2 3 2 2-1 2 4-2 2v2l2 2-2 4-2-1-3 2-1 2h-4l-1-2-3-2-2 1-2-4 2-2v-2L2 9l2-4 2 1z M8.7 12a3.3 3.3 0 1 0 6.6 0 3.3 3.3 0 0 0-6.6 0",
    panel: "M3 4h18v16H3z M9 4v16 M16 9l-3 3 3 3",
    plus: "M5 12h14 M12 5v14", menu: "M3 6h18M3 12h18M3 18h18",
    search: "M3 10a7 7 0 1 0 14 0 7 7 0 0 0-14 0M15 15l6 6",
    exit: "M10 4H4v16h6 M9 12h12 M16 7l5 5-5 5",
    pin: "m15 2 7 7-3 1-5 5v4l-9-9h4l5-5z M3 21l6-6",
    sliders: "M4 6h5 M13 6h7 M4 12h10 M18 12h2 M4 18h2 M10 18h10 M9 4h4v4H9z M14 10h4v4h-4z M6 16h4v4H6z",
    group: "M7 8a3 3 0 1 0 6 0 3 3 0 0 0-6 0 M3 20v-1a6 5 0 0 1 12 0v1 M16 5a3 3 0 0 1 0 6 M17 14a5 5 0 0 1 4 5v1",
    direct: "M8 8a4 4 0 1 0 8 0 4 4 0 0 0-8 0 M5 21v-1a7 6 0 0 1 14 0v1",
  };
  function icon(name) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    const path = document.createElementNS(svg.namespaceURI, "path");
    for (const [k,v] of Object.entries({ viewBox:"0 0 24 24", fill:"none", stroke:"currentColor",
      "stroke-width":"1.75", "stroke-linecap":"round", "stroke-linejoin":"round", "aria-hidden":"true" }))
      svg.setAttribute(k, v);
    path.setAttribute("d", shapes[name]);
    svg.append(path);
    return svg;
  }
  for (const control of shell.querySelectorAll("[data-icon]")) {
    const name=control.textContent.trim();
    if (name) {
      control.title=name;
      control.setAttribute("aria-label", name);
      const span=document.createElement("span");
      span.textContent=name;
      control.replaceChildren(span);
    }
    control.prepend(icon(control.dataset.icon));
  }

  let compact = false, expanded = false;
  try { compact = localStorage.getItem("aionema.rail") === "compact"; } catch {}
  function size(open = false) {
    expanded = narrow.matches && open;
    const collapsed = !narrow.matches && compact;
    shell.classList.toggle("rail-compact",collapsed);
    shell.classList.toggle("rail-drawer",expanded);
    id("main").inert=expanded;
    id("rail-dismiss").hidden=!expanded;
    rail.inert=narrow.matches&&!expanded;
    const fold=id("rail-fold");
    fold.setAttribute("aria-expanded",String(!collapsed));
    const label=collapsed?t("展开侧栏","Expand sidebar"):t("收起侧栏","Collapse sidebar");
    fold.title=label;
    fold.setAttribute("aria-label", label);
    id("rail-open").setAttribute("aria-expanded",String(expanded));
    if (expanded) search.focus();
  }
  function dismiss(focus = false) {
    if (!expanded) return;
    size();
    if (focus) id("rail-open").focus();
  }
  id("rail-fold").onclick = () => {
    if (narrow.matches) return dismiss(true);
    compact=!compact;
    try { localStorage.setItem("aionema.rail",compact?"compact":"regular"); } catch {}
    size();
  };
  id("rail-open").onclick=()=>size(true);
  id("rail-dismiss").onclick=()=>dismiss(true);
  narrow.addEventListener("change",()=>size());
  document.addEventListener("keydown",event=>{
    if (event.key==="Escape" && expanded && !document.querySelector("dialog[open]")) {
      event.preventDefault(); dismiss(true);
    }
  });
  document.addEventListener("aionema-session-ended",()=>{
    search.value="";
    rows.replaceChildren();
    id("room-count").textContent="";
    dismiss();
  });
  size();

  const platformTitle = k => ({onebot:"QQ",telegram:"Telegram",bridge:t("适配器","Bridge"),
    console:t("管理台","Console")})[k]||k;
  function label(r) {
    const s = r.scope;
    return r.alias || r.platform_name || (s.conversation + (s.topic ? " / "+s.topic : ""));
  }
  function select(id,options = false) {
    dismiss();
    const target = store.continuity ? "library" : "chat";
    if (store.view !== target) navigate(target);
    switchRoom(id).then(()=>{
      if (store.room !== id || store.view!==target) return;
      if (options) {
        window.chatOptions.open(id);
      } else if (narrow.matches) document.getElementById("main").focus();
    }).catch(e=>status(e.message));
  }
  function render() {
    const filter=search.value.trim().toLocaleLowerCase();
    const matched=store.rooms.filter(r=>
      [label(r),roomLabel(r),platformTitle(r.scope.platform),r.id]
        .some(v=>v.toLocaleLowerCase().includes(filter)));
    matched.sort((a,b)=>Number(!!b.pinned)-Number(!!a.pinned));
    id("room-count").textContent=filter?matched.length+" / "+store.rooms.length:String(store.rooms.length);
    const list=document.createDocumentFragment(), focus=document.activeElement;
    const restore=rows.contains(focus) ? [focus.dataset.room,focus.className]:null;
    const scroll=rows.scrollTop;
    for (const room of matched) {
      const current=room.id===store.room;
      const title=label(room),scope=room.scope;
      const line=el("div",undefined,"rail-room");
      line.setAttribute("role","listitem");
      line.classList.toggle("chosen",current);
      const choose=el("button",undefined,"rail-select");
      choose.type="button";
      choose.dataset.room=room.id;
      const main=el("span",undefined,"rail-labels");
      const heading=el("strong",title);
      if (room.pinned) heading.prepend(icon("pin"));
      const facts=[platformTitle(scope.platform),scope.audience==="group"?t("群聊","Group"):t("私聊","Direct")];
      if (!store.continuity && room.mode!=="active") facts.push(sourceModeLabel(room.mode));
      main.append(heading,el("small",facts.join(" · ")));
      const mark=el("span",undefined,"rail-avatar");
      mark.append(icon(scope.audience==="group"?"group":"direct"));
      window.qqInbox.avatar(mark, room);
      window.qqInbox.resolveName(room);
      choose.title=title+" · "+roomLabel(room);
      choose.setAttribute("aria-label",title+" · "+facts.join(" · "));
      if (current) choose.setAttribute("aria-current","true");
      choose.append(mark,main);
      choose.onclick=()=>select(room.id);
      line.append(choose);
      if (!store.continuity) {
        const edit=el("button",undefined,"rail-room-options");
        edit.type="button";edit.dataset.room=room.id;
        edit.append(icon("sliders"));
        edit.title=t("对话设置","Chat settings")+" · "+title;
        edit.setAttribute("aria-label",edit.title);
        edit.onclick=()=>select(room.id,true);
        line.append(edit);
      }
      list.append(line);
    }
    if (!matched.length) list.append(el("p",filter?t("没有匹配的对话","No matching chats"):t("还没有对话","No chats yet"),"rail-none"));
    rows.replaceChildren(list);
    rows.scrollTop=scroll;
    if (restore) Array.from(rows.querySelectorAll("button")).find(e=>e.dataset.room===restore[0]&&e.className===restore[1])?.focus({preventScroll:true});
  }
  function active() {
    for (const entry of rows.querySelectorAll(".rail-select")) {
      const selected=entry.dataset.room===store.room;
      entry.parentElement.classList.toggle("chosen",selected);
      if (selected) entry.setAttribute("aria-current","true");
      else entry.removeAttribute("aria-current");
    }
  }
  search.oninput=render;
  search.onkeydown=e=>{
    if (e.key==="Enter"&&!e.isComposing) rows.querySelector(".rail-select")?.click();
    if (e.key==="ArrowDown") {e.preventDefault();rows.querySelector(".rail-select")?.focus();}
    if (e.key==="Escape"&&search.value) {
      e.preventDefault();e.stopPropagation();search.value="";render();
    }
  };
  rows.addEventListener("keydown",e=>{
    if (!["ArrowDown","ArrowUp","Home","End"].includes(e.key)) return;
    const buttons=Array.from(rows.querySelectorAll(".rail-select")), i=buttons.indexOf(e.target);
    if (i<0) return;
    e.preventDefault();
    const next=e.key==="Home"?0:e.key==="End"?buttons.length-1:e.key==="ArrowDown"?i+1:i-1;
    if (next<0) search.focus();
    else buttons[next]?.focus();
  });
  return { render, active, dismiss, label, icon };
})();
