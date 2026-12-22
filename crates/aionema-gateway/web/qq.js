"use strict";

// Keep discovery independent of the selected transcript. A new platform
// message must not switch rooms, clear a draft or reload chat attachments.
window.qqInbox = (() => {
  const t = window.uiText;
  let cursor = "", loading = false, account;
  const roomPath = (room, kind) => "/api/rooms/" + encodeURIComponent(room.id) +
    "/qq-" + kind + "?version=" + room.version + "&life=" + encodeURIComponent($("life-id").textContent);
  const online = () => !$("workspace").hidden && !store.continuity && !store.research &&
    !document.hidden && $("life-id").textContent;
  const usable = room => room?.scope.platform === "onebot" && room.mode !== "disabled" && !store.continuity;
  const connected = room => usable(room) && room.scope.account === store.platforms?.onebot;
  function avatar(container, room, line) {
    if (!connected(room)) return;
    const version = room.version;
    const user = line?.from_subject ? room.scope.account : line?.speaker;
    if (line && (!/^[1-9]\d*$/.test(user) || line.quote_unavailable)) return;
    const image = document.createElement("img");
    image.alt = "";
    image.loading = "lazy";
    image.decoding = "async";
    image.className = "qq-avatar";
    image.setAttribute("aria-hidden", "true");
    image.onload = () => {
      if (container.isConnected && connected(room) && room.version === version && store.rooms.includes(room)) {
        image.classList.add("ready");
        container.replaceChildren(image);
      }
    };
    image.onerror = () => image.remove();
    image.src = roomPath(room, "avatar") + (user ? "&user=" + encodeURIComponent(user) : "");
    container.append(image);
  }

  function showTitle(room) {
    if (store.room === room.id) $("room-title").textContent = window.chatRail.label(room);
  }

  // Some OneBot implementations omit group_name on message events. Query
  // only the connected adapter and keep the numeric fallback on failure.
  async function resolveName(room) {
    if (!connected(room) || room.alias || room.platform_name || room.scope.audience !== "group" ||
        room.queriedVersion === room.version) return;
    const version = room.queriedVersion = room.version;
    try {
      const result = await api(roomPath(room, "group"));
      if (!store.rooms.includes(room) || !connected(room) || room.version !== version ||
          room.platform_name || !result?.name) return;
      room.platform_name = result.name;
      showTitle(room);
      renderRoomOptions();
    } catch { /* The chat remains accessible by its group number. */ }
  }

  function receiveOnly(notice, room) {
    if (!usable(room) || room.mode !== "receive_only" || !canManageLife()) return;
    notice.classList.add("planner-setup");
    const text = el("span");
    text.append(el("strong", t("QQ · 仅接收", "QQ · Receive only")), el("span", t(
      "原文和附件保存在本机。启用后，新消息可交给规划模型和已授权插件处理，可能产生费用。",
      "Messages and attachments stay local. Once enabled, new messages can reach the planner and authorized plugins. Provider charges may apply.",
    )));
    const version = room.version;
    const enable = button(t("启用回复与学习", "Enable replies and learning"), () => {
      window.sourceAccess.setProcessing(room, true, version).catch(error => {
        if (store.room === room.id && store.rooms.includes(room)) status(error.message);
      });
    }, "primary");
    enable.disabled = !!room.updatingAccess;
    notice.replaceChildren(text, enable);
  }

  async function refresh() {
    if (!online() || loading) return;
    const rooms = store.rooms;
    const generation = store.request;
    const observed = rooms.filter(room => room.scope.platform === "onebot")
      .map(room => ({room, version: room.version}));
    loading = true;
    try {
      const data = await api("/api/qq/rooms?after=" + encodeURIComponent(cursor));
      if (!data || !online() || rooms !== store.rooms || generation !== store.request) return;
      if (data.life !== $("life-id").textContent || data.operator !== $("operator").textContent) {
        loginView();
        return;
      }
      // A changed snapshot contains the whole QQ inbox. Reconcile only
      // rooms that have not been edited locally while this read was pending.
      const current = new Map(rooms.map(room => [room.id, room]));
      if (observed.some(({room, version}) => room.updatingAccess ||
          room.version !== version || current.get(room.id) !== room)) return;
      const reconnected = (account === undefined ? store.platforms?.onebot : account) !== data.account;
      account = store.platforms.onebot = data.account;
      let changed = reconnected;
      const present = new Set(data.rooms.map(room => room.id));
      for (const {room} of observed) {
        if (present.has(room.id)) continue;
        if (room.id === store.room) {
          if (store.view === "chat-options") navigate("chat");
          await initialize();
          return;
        }
        rooms.splice(rooms.indexOf(room), 1);
        roomDrafts.delete(room.id);
        forgetSubmitted(room.id);
        changed = true;
      }
      for (const next of data.rooms) {
        const room = current.get(next.id);
        if (!room) {
          rooms.push(next);
          changed = true;
        } else if (!room.updatingAccess && next.version >= room.version) {
          if (reconnected) delete room.queriedVersion;
          if ((updateRoomAccess(room, next) || reconnected) && store.room === room.id) renderTimeline();
          if (room.platform_name !== next.platform_name || room.alias !== next.alias || room.pinned !== next.pinned) {
            room.platform_name = next.platform_name;
            room.alias = next.alias;
            room.pinned = next.pinned;
            showTitle(room);
            changed = true;
          }
        }
      }
      if (!store.room && data.rooms.length) {
        await initialize();
      } else if (changed) renderRoomOptions();
      cursor = data.cursor;
    } catch { /* The next tick retries after a temporary connection failure. */ }
    finally { loading = false; }
  }

  document.addEventListener("aionema-session-ended", () => { cursor = ""; account = undefined; });
  document.addEventListener("visibilitychange", refresh);
  setInterval(refresh, 4000);
  return { avatar, resolveName, receiveOnly };
})();
