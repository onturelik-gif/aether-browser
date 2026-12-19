<script lang="ts">
  import {
    ArrowLeft01Icon,
    ArrowLeft02Icon,
    ArrowRight01Icon,
    Cancel01Icon,
    Download04Icon,
    Globe02Icon,
    IncognitoIcon,
    PinIcon,
    PinOffIcon,
    PlusSignIcon,
    PuzzleIcon,
    RefreshIcon,
    Settings02Icon,
    SidebarLeftIcon,
    VolumeHighIcon,
    VolumeOffIcon,
  } from "@hugeicons/core-free-icons";
  import { SvelteSet } from "svelte/reactivity";
  import { onMount, untrack } from "svelte";
  import { tabs } from "$domain/tabs";
  import { favicons } from "$domain/favicons";
  import { preferences } from "$domain/preferences";
  import { profiles, vault } from "$domain/profiles";
  import SpaceGlyph from "$features/tabs/components/SpaceGlyph.svelte";
  const loadSpaceSwitcher = () => import("$features/tabs/components/SpaceSwitcher.svelte");
  const loadSpaceEditor = () => import("$features/tabs/components/SpaceEditor.svelte");
  import { surface } from "$domain/surface";
  import { uiCommands as ui } from "$domain/ui-commands";
  import { updates } from "$domain/updates";
  import { commands } from "$shared/ipc/bindings";
  import { reducedMotion } from "$shared/lib/motion";
  import { duration } from "$shared/lib/motion";
  import { AddressField, SiteDetails, SiteHead } from "$features/address";
  import { BlockerShield } from "$features/blocker";
  import ToolShelf from "$features/dock/components/ToolShelf.svelte";
  import DownloadsPopover from "$features/downloads/components/DownloadsPopover.svelte";
  import { ExtensionsSection, PinnedExtensions } from "$features/extensions";
  import { UtilityTray } from "$features/sidebar";
  import { forgetTabParent } from "$features/tabs/lib/tab-lineage.svelte";
  import { sidebarTree } from "$features/tabs";
  import {
    sidebarDisplayUnits,
    collapsedSidebarUnits,
    type SidebarDisplayUnit,
  } from "$features/tabs/lib/sidebar-model";
  import { RowDrag } from "$session/row-drag.svelte";
  import * as tabDrag from "$session/tab-drag.svelte";
  import Disclosure from "$shared/ui/Disclosure";
  import DragMark from "$shared/ui/DragMark";
  import FavIcon from "$shared/ui/FavIcon";
  import Icon from "$shared/ui/Icon";
  import { IS_WINDOWS } from "$shared/platform";
  import { openOnBackgroundMiddleClick } from "$features/tabs/lib/middle-click";
  import * as m from "$shared/i18n/messages";
  import type { Snippet } from "svelte";
  import type { TabView } from "$shared/ipc/bindings";

  let {
    onSelect,
    onSettings,
  }: {
    onSelect: (id: string) => void;
    onSettings: () => void;
  } = $props();

  let tree = $derived(sidebarTree(tabs.sidebarNodes(), tabs.tabs()));
  let pinnedTabs = $derived(
    tree.favorites.flatMap((entry) => (entry.kind === "tab" ? [entry.tab] : [])),
  );
  // Only detach opener links after native has moved a member back to the root.
  let previouslyGrouped = new Set<string>();
  $effect(() => {
    const grouped = new Set<string>();
    for (const node of tabs.sidebarNodes()) {
      if (node.section !== "today" || node.kind.type !== "tab") continue;
      const id = node.kind.tab_id;
      if (node.parent_id) grouped.add(id);
      else if (previouslyGrouped.has(id)) untrack(() => forgetTabParent(id));
    }
    previouslyGrouped = grouped;
  });

  let displayUnits = $derived(sidebarDisplayUnits("today", tree.today, tabs.splitGroup()));
  const folded = new SvelteSet<string>();
  let hiddenUnits = $derived(collapsedSidebarUnits(displayUnits, folded, tabs.activeId()));

  let activeId = $derived(tabs.activeId());
  let activeTab = $derived(tabs.activeTab());
  let incognito = $derived(tabs.profile()?.kind === "incognito");
  let regularProfileName = $derived(profiles.current()?.name ?? "");
  let updateState = $derived(updates.status());
  let updateReady = $derived(updateState.state === "ready");
  let updateBusy = $derived(
    updateState.state === "installing" || updates.pendingRelaunch(),
  );
  const stripMiddleClick = openOnBackgroundMiddleClick(tabs.open);

  let headerEl = $state<HTMLElement>();
  let tabStripEl = $state<HTMLElement>();
  let bookmarksEl = $state<HTMLElement>();
  let tabDropBefore = $state<string | null>(null);
  let dropIntoGroup = $state<string | null>(null);
  let tabDropAtEnd = $state(false);
  let groupDragKey = $state<string | null>(null);
  let canScrollLeft = $state(false);
  let canScrollRight = $state(false);
  let hasTabOverflow = $derived(canScrollLeft || canScrollRight);

  function updateTabStripScroll() {
    if (!tabStripEl) {
      canScrollLeft = false;
      canScrollRight = false;
      return;
    }
    const max = tabStripEl.scrollWidth - tabStripEl.clientWidth;
    const offset = Math.abs(tabStripEl.scrollLeft);
    const rtl = getComputedStyle(tabStripEl).direction === "rtl";
    canScrollLeft = max > 2 && (rtl ? offset < max - 2 : offset > 2);
    canScrollRight = max > 2 && (rtl ? offset > 2 : offset < max - 2);
  }

  function revealActiveTab() {
    const id = activeId;
    if (!id || !tabStripEl) return;
    if (tabStripEl.scrollWidth <= tabStripEl.clientWidth) return;
    const el = tabStripEl.querySelector<HTMLElement>(`[data-topbar-tab="${CSS.escape(id)}"]`);
    el?.scrollIntoView({ inline: "nearest", block: "nearest", behavior: "instant" });
  }

  let scrollUpdateRaf = 0;
  function scheduleTabStripScrollUpdate(keepActiveVisible = false) {
    if (scrollUpdateRaf) return;
    scrollUpdateRaf = requestAnimationFrame(() => {
      scrollUpdateRaf = 0;
      updateTabStripScroll();
      if (keepActiveVisible) {
        requestAnimationFrame(() => {
          revealActiveTab();
          updateTabStripScroll();
        });
      }
    });
  }

  function scrollTabStripBy(delta: number) {
    tabStripEl?.scrollBy({ left: delta, behavior: reducedMotion() ? "instant" : "smooth" });
  }

  $effect(() => {
    if (!tabStripEl) return;
    updateTabStripScroll();
    const ro = new ResizeObserver(() => scheduleTabStripScrollUpdate(true));
    ro.observe(tabStripEl);
    return () => {
      ro.disconnect();
      if (scrollUpdateRaf) {
        cancelAnimationFrame(scrollUpdateRaf);
        scrollUpdateRaf = 0;
      }
    };
  });

  $effect(() => {
    void displayUnits.length;
    scheduleTabStripScrollUpdate();
  });

  let lastRevealedActiveId: string | null = null;
  $effect(() => {
    const id = activeId;
    if (!id || !tabStripEl) return;
    if (id === lastRevealedActiveId) return;
    lastRevealedActiveId = id;
    // Only an authoritative selection change reveals a tab. Background inserts
    // must leave the user's scroll position and keyboard focus alone.
    revealActiveTab();
    scheduleTabStripScrollUpdate();
  });

  function computeTabDrop(clientX: number, excludeIds: Set<string>): { before: string | null; atEnd: boolean } {
    if (!tabStripEl) return { before: null, atEnd: false };
    const els = Array.from(tabStripEl.querySelectorAll<HTMLElement>("[data-topbar-tab]"));
    for (const el of els) {
      const id = el.dataset.topbarTab;
      if (!id || excludeIds.has(id)) continue;
      const r = el.getBoundingClientRect();
      if (clientX < r.left + r.width / 2) {
        return { before: id, atEnd: false };
      }
    }
    return { before: null, atEnd: true };
  }

  // The leading edge of a group is a root insertion point, even when folded.
  // Its label and the trailing half of its last member append inside the group.
  function tabDestination(x: number, dragged: string) {
    const rtl = tabStripEl && getComputedStyle(tabStripEl).direction === "rtl";
    const rows = tabStripEl?.querySelectorAll<HTMLElement>("[data-group-folder-id], [data-topbar-tab]");
    for (const row of rows ?? []) {
      const { groupFolderId, topbarTab, parentGroup, groupLast } = row.dataset;
      const rect = row.getBoundingClientRect();
      const offset = rtl ? rect.right - x : x - rect.left;
      if (topbarTab === dragged) {
        if (offset >= 0 && offset < rect.width) return null;
        continue;
      }
      if (groupFolderId) {
        if (offset < Math.min(16, rect.width / 3)) return { before: groupFolderId, group: null };
        if (offset < rect.width) return { before: null, group: groupFolderId };
      } else if (topbarTab) {
        if (offset < rect.width / 2) return { before: topbarTab, group: parentGroup ?? null };
        if (parentGroup && groupLast && offset < rect.width - 12) {
          return { before: null, group: parentGroup };
        }
      }
    }
    return { before: null, group: null };
  }

  function previewTabDrop(x: number, id: string) {
    const target = tabDestination(x, id);
    tabDropBefore = target?.before ?? null;
    dropIntoGroup = target?.before ? null : (target?.group ?? null);
    tabDropAtEnd = !!target && !target.before && !target.group;
  }

  function groupTabIds(groupKey: string): string[] {
    const out: string[] = [];
    let depth: number | undefined;
    for (const unit of displayUnits) {
      if (depth === undefined) {
        if (unit.kind === "folder" && unit.key === groupKey) depth = unit.depth;
        continue;
      }
      if (unit.depth <= depth) break;
      for (const tab of unitTabs(unit)) out.push(tab.id);
    }
    return out;
  }

  // Horizontal drag-to-reorder for bookmarks in the TopBar bookmarks row.
  let bmDrag = $state<{
    id: string;
    startX: number;
    startY: number;
    x: number;
    y: number;
    active: boolean;
    dropBefore: string | null;
    dropAtEnd: boolean;
  } | null>(null);
  let bmSwallowClick = false;

  function computeBookmarkDrop(clientX: number, draggedId: string): { before: string | null; atEnd: boolean } {
    if (!bookmarksEl) return { before: null, atEnd: false };
    const items = Array.from(
      bookmarksEl.querySelectorAll<HTMLElement>("[data-bookmark-item]"),
    );
    for (const el of items) {
      const id = el.dataset.bookmarkItem;
      if (!id || id === draggedId) continue;
      const r = el.getBoundingClientRect();
      if (clientX < r.left + r.width / 2) {
        return { before: id, atEnd: false };
      }
    }
    return { before: null, atEnd: true };
  }

  function handleBookmarkPointerDown(e: PointerEvent, id: string) {
    if (e.button !== 0) return;
    (e.currentTarget as HTMLElement)?.setPointerCapture?.(e.pointerId);
    bmDrag = {
      id,
      startX: e.clientX,
      startY: e.clientY,
      x: e.clientX,
      y: e.clientY,
      active: false,
      dropBefore: null,
      dropAtEnd: false,
    };
  }

  function handleBookmarkPointerMove(e: PointerEvent) {
    if (!bmDrag) return;
    const dx = e.clientX - bmDrag.startX;
    const dy = e.clientY - bmDrag.startY;
    if (!bmDrag.active && Math.hypot(dx, dy) < 6) return;
    const target = computeBookmarkDrop(e.clientX, bmDrag.id);
    bmDrag = {
      ...bmDrag,
      active: true,
      x: e.clientX,
      y: e.clientY,
      dropBefore: target.before,
      dropAtEnd: target.atEnd,
    };
  }

  function handleBookmarkPointerUp(e: PointerEvent) {
    if (!bmDrag) return;
    const cur = bmDrag;
    bmDrag = null;
    if (!cur.active) return;
    bmSwallowClick = true;
    setTimeout(() => {
      bmSwallowClick = false;
    }, 0);
    const outsideWindow =
      e.clientX < -16 ||
      e.clientX > window.innerWidth + 16 ||
      e.clientY < -16 ||
      e.clientY > window.innerHeight + 16;
    if (outsideWindow) {
      const sx = Math.round(window.screenX + e.clientX);
      const sy = Math.round(window.screenY + e.clientY);
      void commands.runCommand(`tab.detach=${cur.id},${sx},${sy}`).catch(() => {});
      return;
    }
    const barBottom = headerEl?.getBoundingClientRect().bottom ?? 108;
    if (e.clientY > barBottom + 12) {
      tabs.dropTab(cur.id, e.clientX, e.clientY);
      return;
    }
    const target = computeBookmarkDrop(e.clientX, cur.id);
    void tabDrag.move(cur.id, true, target.before);
  }

  function handleBookmarkPointerCancel() {
    bmDrag = null;
  }

  const drag = new RowDrag({
    list: () => undefined,
    reorder: () => null,
    drop: ({ id, x, y, over, before }) => {
      tabDropBefore = null;
      tabDropAtEnd = false;
      if (over?.closest("[data-essentials-drop]")) {
        if (tabDrag.keepable(id)) {
          void tabDrag.move(id, true, before);
        }
        return;
      }
      const outsideWindow =
        x < -16 ||
        x > window.innerWidth + 16 ||
        y < -16 ||
        y > window.innerHeight + 16;
      if (outsideWindow) {
        const sx = Math.round(window.screenX + x);
        const sy = Math.round(window.screenY + y);
        void commands.runCommand(`tab.detach=${id},${sx},${sy}`).catch(() => {});
        return;
      }
      const barBottom = headerEl?.getBoundingClientRect().bottom ?? 108;
      if (y > barBottom) {
        tabs.dropTab(id, x, y);
        return;
      }
      const strip = tabStripEl?.getBoundingClientRect();
      if (!strip || y < strip.top - 12 || y > strip.bottom + 12 || x < strip.left || x > strip.right) return;
      const target = tabDestination(x, id);
      if (!target) return;
      if (target.group) {
        const before = target.before ? `|${target.before}` : "";
        void commands.runCommand(`tab.groupAdd=${id}|${target.group}${before}`).catch(() => {});
        return;
      }
      void tabDrag.move(id, false, target.before);
    },
  });

  $effect(() => {
    const g = drag.ghost;
    dropIntoGroup = null;
    if (!g) {
      tabDropBefore = null;
      tabDropAtEnd = false;
      return;
    }
    const stripRect = tabStripEl?.getBoundingClientRect();
    if (stripRect && g.y >= stripRect.top - 12 && g.y <= stripRect.bottom + 12) {
      previewTabDrop(g.x, g.id);
    } else {
      tabDropBefore = null;
      tabDropAtEnd = false;
      return;
    }
    if (!tabStripEl) return;
    const edge = 36;
    const dir =
      g.x < stripRect.left + edge ? -1 : g.x > stripRect.right - edge ? 1 : 0;
    if (dir === 0) return;
    let raf = 0;
    const tick = () => {
      if (!tabStripEl || !drag.ghost) return;
      tabStripEl.scrollLeft += dir * 10;
      updateTabStripScroll();
      previewTabDrop(drag.ghost.x, drag.ghost.id);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });

  $effect(() => () => drag.abandon());

  function hasLinkDrag(dt: DataTransfer | null): boolean {
    if (!dt || groupDragKey !== null) return false;
    const types = Array.from(dt.types ?? []);
    if (types.includes("Files")) return false;
    return types.includes("text/uri-list") || types.includes("text/plain");
  }

  function extractDroppedUrl(dt: DataTransfer | null): string | null {
    if (!dt) return null;
    const uriList = dt.getData("text/uri-list");
    const candidate = uriList
      ? uriList
          .split(/\r?\n/)
          .map((l) => l.trim())
          .find((l) => l && !l.startsWith("#")) ?? ""
      : dt.getData("text/plain").trim();
    if (!candidate) return null;
    try {
      const parsed = new URL(candidate);
      if (parsed.protocol === "http:" || parsed.protocol === "https:") return parsed.href;
    } catch {
      // ignore non-URL text
    }
    return null;
  }

  function onStripDragOver(e: DragEvent) {
    if (groupDragKey) {
      e.preventDefault();
      return;
    }
    if (!hasLinkDrag(e.dataTransfer)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
    const target = computeTabDrop(e.clientX, new Set());
    tabDropBefore = target.before;
    tabDropAtEnd = target.atEnd;
  }

  function onStripDragLeave(e: DragEvent) {
    if (!hasLinkDrag(e.dataTransfer)) return;
    const next = e.relatedTarget as Node | null;
    if (next && (e.currentTarget as HTMLElement).contains(next)) return;
    tabDropBefore = null;
    tabDropAtEnd = false;
  }

  function onStripDrop(e: DragEvent) {
    if (groupDragKey !== null) {
      e.preventDefault();
      const unit = findGroupUnit(groupDragKey);
      groupDragKey = null;
      if (e.target !== tabStripEl && !(e.target instanceof Element && e.target.closest(".topbar-drag-spacer"))) return;
      if (unit?.kind === "folder" && unit.groupMeta?.persisted) {
        const id = unit.groupMeta.folderId ?? unit.node.id;
        void commands.runCommand(`group.move=${id}|`).catch(() => {});
      }
      return;
    }
    const url = extractDroppedUrl(e.dataTransfer);
    const target = computeTabDrop(e.clientX, new Set());
    tabDropBefore = null;
    tabDropAtEnd = false;
    if (!url) return;
    e.preventDefault();
    e.stopPropagation();
    void commands.runCommand(`tab.openBg=${target.before ?? ""}|${url}`).catch(() => {});
  }

  let lastLinkDropSeq = 0;
  $effect(() => {
    const cmd = ui.uiCommand();
    if (!cmd.id.startsWith("linkDrag.drop=") || cmd.seq === lastLinkDropSeq) return;
    lastLinkDropSeq = cmd.seq;
    const payload = cmd.id.slice("linkDrag.drop=".length);
    const sep = payload.indexOf("|");
    if (sep === -1) return;
    const [xs, ys] = payload.slice(0, sep).split(",");
    const x = Number(xs);
    const y = Number(ys);
    const url = payload.slice(sep + 1);
    if (!Number.isFinite(x) || !Number.isFinite(y) || !url) return;
    const rowRect = headerEl?.querySelector(".topbar-tabs-row")?.getBoundingClientRect();
    if (!rowRect) return;
    if (x >= rowRect.left && x <= rowRect.right && y >= 0 && y <= rowRect.bottom + 8) {
      const target = computeTabDrop(x, new Set());
      void commands.runCommand(`tab.openBg=${target.before ?? ""}|${url}`).catch(() => {});
    }
  });

  function parsedGroupNames(): Record<string, string> {
    const raw = preferences.value("tabs.group-names");
    if (!raw) return {};
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return parsed as Record<string, string>;
      }
    } catch {}
    return {};
  }

  const GROUP_COLORS = [
    { index: 0, label: "Mavi", hex: "#5b9bd5" },
    { index: 1, label: "Mor", hex: "#8286c3" },
    { index: 2, label: "Turkuaz", hex: "#58a8a2" },
    { index: 3, label: "Kehribar", hex: "#c9a050" },
    { index: 4, label: "Gül", hex: "#c97296" },
    { index: 5, label: "Yeşil", hex: "#5ca882" },
    { index: 6, label: "Turuncu", hex: "#d97a54" },
    { index: 7, label: "Gri", hex: "#8f9bb0" },
  ] as const;

  function findGroupUnit(key: string) {
    return displayUnits.find((u) => u.kind === "folder" && u.key === key);
  }

  function groupLabel(key: string, fallback: string): string {
    const unit = findGroupUnit(key);
    if (unit?.kind === "folder" && unit.groupMeta?.persisted) {
      return unit.node.kind.name || fallback;
    }
    void groupNameVersion;
    const saved = parsedGroupNames()[key];
    return typeof saved === "string" && saved.trim() ? saved.trim() : fallback;
  }

  function isGroupCollapsed(key: string): boolean {
    const unit = findGroupUnit(key);
    if (unit?.kind === "folder" && unit.groupMeta?.persisted) {
      return Boolean(unit.node.kind.collapsed);
    }
    return folded.has(key);
  }

  let groupNameVersion = $state(0);
  let stripMenu = $state<{ x: number; y: number } | null>(null);
  let groupMenu = $state<{
    key: string;
    folderId: string | null;
    colorIndex: number;
    name: string;
    x: number;
    y: number;
  } | null>(null);
  let renamingGroup = $state(false);
  let renameGroupDraft = $state("");

  function closeTopMenus() {
    if (stripMenu || groupMenu) {
      stripMenu = null;
      groupMenu = null;
      renamingGroup = false;
      void commands.runCommand("topbar.popover=clear").catch(() => {});
    }
  }

  function openStripMenu(event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    groupMenu = null;
    renamingGroup = false;
    const w = 216;
    const h = 116;
    const x = Math.min(event.clientX, Math.max(8, window.innerWidth - w - 8));
    const y = Math.min(event.clientY, Math.max(8, window.innerHeight - h - 8));
    stripMenu = { x, y };
    void commands
      .runCommand(`topbar.popover=${Math.round(x)},${Math.round(y)},${w},${h}`)
      .catch(() => {});
  }

  function openGroupMenu(
    event: MouseEvent,
    key: string,
    fallbackName: string,
    folderId: string | null,
    colorIndex: number,
  ) {
    event.preventDefault();
    event.stopPropagation();
    stripMenu = null;
    renamingGroup = false;
    const currentName = groupLabel(key, fallbackName);
    renameGroupDraft = currentName;
    const w = 236;
    const h = folderId ? 248 : 164;
    const x = Math.min(event.clientX, Math.max(8, window.innerWidth - w - 8));
    const y = Math.min(event.clientY, Math.max(8, window.innerHeight - h - 8));
    groupMenu = { key, folderId, colorIndex, name: currentName, x, y };
    void commands
      .runCommand(`topbar.popover=${Math.round(x)},${Math.round(y)},${w},${h}`)
      .catch(() => {});
  }

  function saveGroupRename() {
    if (!groupMenu) return;
    const trimmed = renameGroupDraft.trim();
    if (groupMenu.folderId) {
      if (trimmed) {
        void commands.runCommand(`group.rename=${groupMenu.folderId}|${trimmed}`).catch(() => {});
      }
      closeTopMenus();
      return;
    }
    const map = { ...parsedGroupNames() };
    if (trimmed) map[groupMenu.key] = trimmed;
    else delete map[groupMenu.key];
    const entries = Object.entries(map).slice(-128);
    const serialized = entries.length > 0 ? JSON.stringify(Object.fromEntries(entries)) : "";
    void preferences.set("tabs.group-names", serialized);
    groupNameVersion += 1;
    closeTopMenus();
  }

  function setGroupColor(folderId: string, colorIndex: number) {
    void commands.runCommand(`group.color=${folderId}|${colorIndex}`).catch(() => {});
    if (groupMenu && groupMenu.folderId === folderId) {
      groupMenu = { ...groupMenu, colorIndex };
    }
  }

  function ungroupFolder(folderId: string) {
    closeTopMenus();
    void commands.runCommand(`group.ungroup=${folderId}`).catch(() => {});
  }

  function closeGroupTabs(key: string, folderId?: string | null) {
    closeTopMenus();
    if (folderId) {
      void commands.runCommand(`group.close=${folderId}`).catch(() => {});
      return;
    }
    const ids = groupTabIds(key);
    for (const tid of ids) {
      tabs.close(tid);
    }
  }

  function reloadGroupTabs(key: string) {
    const ids = groupTabIds(key);
    closeTopMenus();
    for (const tid of ids) {
      void commands.tabsReload(tid);
    }
  }

  $effect(() => {
    if (!stripMenu && !groupMenu) return;
    const onDown = (e: PointerEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest(".topbar-ctx-menu")) return;
      closeTopMenus();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeTopMenus();
    };
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });

  function toggleGroup(key: string, folderId?: string | null) {
    if (folderId) {
      void commands.runCommand(`group.toggle=${folderId}`).catch(() => {});
      return;
    }
    if (folded.has(key)) folded.delete(key);
    else folded.add(key);
  }

  function rootIdForDrop(beforeTabId: string | null): string {
    if (!beforeTabId) return "";
    const unit = displayUnits.find((u) => u.kind === "tab" && u.tab.id === beforeTabId);
    if (unit?.kind === "tab" && unit.node.parent_id) return unit.node.parent_id;
    return beforeTabId;
  }

  const PIN_STORAGE_KEY = "aether.topbar.pinned";
  let topPinned = $state<boolean>(
    typeof localStorage === "undefined"
      ? true
      : localStorage.getItem(PIN_STORAGE_KEY) !== "false",
  );
  // Floating overlay auto-hide state machine matching Sidebar.svelte
  let away = $derived(!topPinned && Boolean(activeTab?.url));
  let armed = $state(false);
  let peeking = $state(false);
  let pointerIn = $state(false);
  let extOpen = $state(false);
  let dlOpen = $state(false);
  let dlActive = $state(false);
  let dlUnseenCompleted = $state(false);
  let utilityOpen = $state(false);
  let profileOpen = $state(false);
  let spaceOpen = $state(false);
  let editingSpace = $state<import("$shared/ipc/bindings").SpaceView | null>(null);
  let editingSpaceFresh = $state(false);
  let spaceChipEl = $state<HTMLButtonElement>();
  let spacePopoverEl = $state<HTMLDivElement>();
  let spacePopoverPos = $state<{ x: number; y: number }>({ x: 8, y: 40 });
  let activeSpace = $derived(tabs.activeSpace());
  let allSpaces = $derived(tabs.spaces());
  let inVault = $derived(vault.inVault());

  function closeTopSpaceMenu() {
    spaceOpen = false;
    editingSpace = null;
    editingSpaceFresh = false;
    void commands.runCommand("topbar.popover=off").catch(() => {});
  }

  function toggleTopSpaceMenu() {
    if (spaceOpen) {
      closeTopSpaceMenu();
      return;
    }
    const rect = spaceChipEl?.getBoundingClientRect();
    const x = Math.round(rect?.left ?? 8);
    const y = Math.round((rect?.bottom ?? 36) + 4);
    spacePopoverPos = { x, y };
    spaceOpen = true;
  }

  $effect(() => {
    if (!spaceOpen || !spacePopoverEl) return;
    const syncBounds = () => {
      if (!spacePopoverEl) return;
      const r = spacePopoverEl.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        void commands
          .runCommand(
            `topbar.popover=${Math.floor(r.left)},${Math.floor(r.top)},${Math.ceil(r.width)},${Math.ceil(r.height)}`,
          )
          .catch(() => {});
      }
    };
    syncBounds();
    const ro = new ResizeObserver(syncBounds);
    ro.observe(spacePopoverEl);
    return () => ro.disconnect();
  });

  $effect(() => {
    if (!spaceOpen) return;
    const onDown = (e: PointerEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest(".topbar-space-popover") || target?.closest(".topbar-space-chip")) return;
      closeTopSpaceMenu();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        closeTopSpaceMenu();
      }
    };
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });

  let chromeRaised = false;
  let peekGeneration = 0;
  let atEdge = false;
  let overCard = false;
  const CUT_TO_CARD = IS_WINDOWS;
  const CUT_LEAD_MS = 34;
  const SETTLE_MS = 520;
  const LINGER_MS = 280;
  const slides = () => !reducedMotion();
  let opened = 0;
  let linger: ReturnType<typeof setTimeout> | undefined;
  let lowered: ReturnType<typeof setTimeout> | undefined;

  function lowerChrome(slide = false) {
    if (!chromeRaised) return;
    chromeRaised = false;
    void commands.sidebarPeek(false, false, slide);
  }

  function endPeek() {
    peekGeneration++;
    clearTimeout(linger);
    clearTimeout(lowered);
    lowered = undefined;
    lowerChrome(false);
    peeking = false;
  }

  function peek() {
    const generation = ++peekGeneration;
    clearTimeout(linger);
    clearTimeout(lowered);
    lowered = undefined;
    if (!peeking) opened = performance.now();
    if (peeking) {
      chromeRaised = true;
      void commands.sidebarPeek(true, true, slides());
      return;
    }
    if (CUT_TO_CARD) {
      peeking = true;
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (generation === peekGeneration && away && peeking) {
            chromeRaised = true;
            void commands.sidebarPeek(true, true, slides());
          }
        }),
      );
      return;
    }
    chromeRaised = true;
    void commands.sidebarPeek(true, true, false).then(() =>
      requestAnimationFrame(() => {
        if (generation === peekGeneration && away) peeking = true;
      }),
    );
  }

  function needed(): boolean {
    if (extOpen || dlOpen || utilityOpen || profileOpen || spaceOpen || drag.ghost !== null || bmDrag?.active)
      return true;
    const active = document.activeElement;
    return (
      document.hasFocus() &&
      active instanceof HTMLElement &&
      Boolean(headerEl?.contains(active)) &&
      (active instanceof HTMLInputElement || active.matches(":focus-visible"))
    );
  }

  function release() {
    clearTimeout(linger);
    const settling = Math.max(0, opened + SETTLE_MS - performance.now());
    linger = setTimeout(
      () => {
        if (!away || pointerIn || atEdge || overCard || needed()) return;
        if (CUT_TO_CARD) {
          lowerChrome(slides());
          lowered = setTimeout(() => {
            peeking = false;
            lowered = setTimeout(() => (lowered = undefined), duration("page"));
          }, CUT_LEAD_MS);
          return;
        }
        peeking = false;
        void commands.sidebarPeek(true, false, false);
        lowered = setTimeout(() => {
          lowered = undefined;
          lowerChrome(false);
        }, duration("page"));
      },
      Math.max(LINGER_MS, settling),
    );
  }

  function toggleTopPin() {
    topPinned = !topPinned;
    try {
      localStorage.setItem(PIN_STORAGE_KEY, topPinned ? "true" : "false");
    } catch {}
  }

  $effect(() => {
    const hidden = away;
    if (!hidden) {
      untrack(() => {
        armed = false;
        endPeek();
      });
    } else {
      requestAnimationFrame(() => {
        if (away) armed = true;
      });
    }
    void commands.runCommand(hidden ? "topbar.watch=on" : "topbar.watch=off").catch(() => {});
    void commands.sidebarSetHidden(hidden);
  });

  $effect(() => {
    const anyPopover = extOpen || dlOpen || utilityOpen || profileOpen || spaceOpen;
    if (!anyPopover) {
      void commands.runCommand("topbar.popover=off").catch(() => {});
      if (away && peeking && !pointerIn && !atEdge && !overCard) untrack(() => release());
      return;
    }
    if (away) untrack(() => peek());

    let disposed = false;
    let observer: ResizeObserver | undefined;
    let settleTimer: ReturnType<typeof setTimeout> | undefined;

    const sendRect = () => {
      if (disposed) return;
      const panel = headerEl?.querySelector<HTMLElement>('.ui-disclosure-panel[data-open="true"]');
      if (!panel) return;
      const r = panel.getBoundingClientRect();
      // Undo in-flight scale(0.96) transform so Win32 clip matches final panel edges pixel-for-pixel.
      const w = Math.max(r.width, panel.offsetWidth);
      const h = Math.max(r.height, panel.offsetHeight);
      if (w <= 10 || h <= 10) return;
      const alignEnd = panel.dataset.align === "end";
      const left = alignEnd ? r.right - w : r.left;
      const top = r.top;
      const cmd = `topbar.popover=${Math.max(0, Math.floor(left))},${Math.max(0, Math.floor(top))},${Math.ceil(w)},${Math.ceil(h)}`;
      void commands.runCommand(cmd).catch(() => {});
    };

    const raf = requestAnimationFrame(() => {
      sendRect();
      const panel = headerEl?.querySelector<HTMLElement>('.ui-disclosure-panel[data-open="true"]');
      if (panel && typeof ResizeObserver !== "undefined") {
        observer = new ResizeObserver(() => sendRect());
        observer.observe(panel);
      }
      settleTimer = setTimeout(sendRect, 200);
    });

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      clearTimeout(settleTimer);
      observer?.disconnect();
    };
  });

  onMount(() => {
    void profiles.retain();
    const onTopEdge = (event: Event) => {
      if (!(event instanceof CustomEvent) || typeof event.detail?.near !== "boolean") return;
      atEdge = event.detail.near;
      overCard = event.detail.over === true;
      if (!away) return;
      if (atEdge) peek();
      else if (peeking && !pointerIn && !overCard) release();
    };
    const onBlur = () => {
      pointerIn = false;
      atEdge = false;
      overCard = false;
      if (away && peeking) release();
    };
    const onLeaveDoc = () => {
      pointerIn = false;
      if (away && peeking) release();
    };
    window.addEventListener("zephium:topbar-edge", onTopEdge);
    window.addEventListener("blur", onBlur);
    document.documentElement.addEventListener("mouseleave", onLeaveDoc);
    return () => {
      profiles.release();
      window.removeEventListener("zephium:topbar-edge", onTopEdge);
      window.removeEventListener("blur", onBlur);
      document.documentElement.removeEventListener("mouseleave", onLeaveDoc);
    };
  });

  $effect(() => () => {
    endPeek();
    void commands.runCommand("topbar.popover=off").catch(() => {});
    void commands.runCommand("topbar.watch=off").catch(() => {});
    void commands.sidebarSetHidden(false);
  });

  function switchToSidebar() {
    endPeek();
    void commands.runCommand("topbar.popover=off").catch(() => {});
    void commands.runCommand("topbar.watch=off").catch(() => {});
    void commands.sidebarSetHidden(false);
    void preferences.set("sidebar.mode", "default");
  }

  function selectTab(id: string) {
    if (drag.swallowClick()) return;
    onSelect(id);
  }

  function handleTabMouseUp(event: MouseEvent, id: string, closable: boolean) {
    if (event.button === 1 && closable) {
      event.preventDefault();
      tabs.close(id);
    }
  }

  let pinnedIds = $derived(new Set(pinnedTabs.map((t) => t.id)));

  function openBookmarkInCurrent(tab: TabView) {
    if (bmSwallowClick) return;
    const url = tab.url;
    // In TopBar mode, Favorites behave as bookmarks; unload any background
    // favorite view that is playing/muted audio so it never keeps playing
    // as a ghost tab behind the regular tabs.
    if (tab.audio) {
      tabs.close(tab.id);
    }
    if (!url) {
      onSelect(tab.id);
      return;
    }
    if (activeId && pinnedIds.has(activeId)) {
      const prevFav = activeId;
      void commands.runCommand(`bookmark.openTab=${url}`).catch(() => {});
      if (prevFav !== tab.id || !tab.audio) {
        tabs.close(prevFav);
      }
      return;
    }
    if (activeId && !pinnedIds.has(activeId)) {
      tabs.navigate(activeId, url);
    } else {
      void commands.runCommand(`bookmark.openTab=${url}`).catch(() => {});
    }
  }

  function handleBookmarkMouseDown(event: MouseEvent) {
    if (event.button === 1) {
      event.preventDefault();
    }
  }

  function handleBookmarkMouseUp(event: MouseEvent, tab: TabView) {
    if (event.button === 1) {
      event.preventDefault();
      if (tab.url) {
        void commands.runCommand(`bookmark.newTab=${tab.url}`).catch(() => {});
      } else {
        onSelect(tab.id);
      }
    }
  }

  function bookmarkName(tab: TabView): string {
    if (tab.title && tab.title.trim()) return tab.title.trim();
    if (tab.url) {
      try {
        const host = new URL(tab.url).hostname.replace(/^www\./, "");
        const base = host.split(".")[0] ?? host;
        return base.charAt(0).toUpperCase() + base.slice(1);
      } catch {}
    }
    return m.untitled_tab();
  }

  function unitTabs(unit: SidebarDisplayUnit): TabView[] {
    if (unit.kind === "tab") return [unit.tab];
    if (unit.kind === "split") return unit.tabs.map((t) => t.tab);
    return [];
  }
</script>

<div
  role="banner"
  bind:this={headerEl}
  class="aether-topbar"
  data-windows={IS_WINDOWS || undefined}
  data-hidden={away || undefined}
  data-armed={(away && armed) || undefined}
  data-peek={(away && peeking) || undefined}
  data-menu-material={IS_WINDOWS && away ? "opaque" : undefined}
  onpointerenter={() => {
    pointerIn = true;
    clearTimeout(linger);
  }}
  onpointermove={() => {
    if (!pointerIn) {
      pointerIn = true;
      clearTimeout(linger);
    }
  }}
  onpointerleave={() => {
    pointerIn = false;
    if (away && peeking) release();
  }}
  onfocusout={(event: FocusEvent) => {
    const next = event.relatedTarget;
    if (!away || !peeking) return;
    if (!(next instanceof Node) || !headerEl?.contains(next)) release();
  }}
>
  <!-- Row 1: Classic Chrome/Edge horizontal tab strip with horizontal tab groups & drag-to-split -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="topbar-tabs-row"
    data-tauri-drag-region
    {...stripMiddleClick}
    ondragover={onStripDragOver}
    ondragleave={onStripDragLeave}
    ondrop={onStripDrop}
    oncontextmenu={(e) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest(".topbar-tab") || target?.closest(".topbar-group-chip") || target?.closest(".topbar-space-chip")) return;
      openStripMenu(e);
    }}
  >
    {#if !profiles.inPrivate() && activeSpace}
      <button
        bind:this={spaceChipEl}
        type="button"
        class="topbar-space-chip"
        class:in-vault={inVault}
        title={inVault ? "Özel Alan (İzole)" : `Alan: ${activeSpace.name}`}
        onclick={toggleTopSpaceMenu}
      >
        <SpaceGlyph icon={activeSpace.icon} color={activeSpace.color} />
        <span class="topbar-space-name">{inVault ? "Özel Alan" : activeSpace.name}</span>
      </button>
    {/if}
    {#if hasTabOverflow}
      <button
        type="button"
        class="topbar-strip-scroll"
        disabled={!canScrollLeft}
        aria-label="Sekmeleri sola kaydır"
        title="Sekmeleri sola kaydır"
        onclick={() => scrollTabStripBy(-262)}
      >
        <Icon icon={ArrowLeft01Icon} size={13} strokeWidth={2} />
      </button>
    {/if}
    <div
      bind:this={tabStripEl}
      class="topbar-tab-strip"
      role="tablist"
      aria-label="Sekmeler"
      data-overflow-left={canScrollLeft || undefined}
      data-overflow-right={canScrollRight || undefined}
      data-drop-end={tabDropAtEnd || undefined}
      onscroll={updateTabStripScroll}
      onwheel={(e) => {
        if (!tabStripEl) return;
        const max = tabStripEl.scrollWidth - tabStripEl.clientWidth;
        if (max <= 2) return;
        const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
        if (delta !== 0) {
          tabStripEl.scrollLeft += delta;
          e.preventDefault();
        }
      }}
    >
      {#each displayUnits as unit (unit.key)}
        {#if unit.kind === "folder"}
          {@const folderId = unit.groupMeta?.persisted ? (unit.groupMeta.folderId ?? unit.node.id) : null}
          {@const collapsed = folderId ? Boolean(unit.node.kind.collapsed) : folded.has(unit.key)}
          {@const colorIdx = unit.groupMeta?.colorIndex ?? 0}
          <button
            type="button"
            class={`topbar-group-chip aether-tint-${colorIdx}`}
            draggable="true"
            data-collapsed={collapsed || undefined}
            data-group-folder-id={folderId ?? undefined}
            data-drop-before={(folderId && tabDropBefore === folderId) || undefined}
            data-drop-inside={(folderId && dropIntoGroup === folderId) || undefined}
            title={collapsed ? "Grubu aç · Sürükleyerek taşı · Sağ tık: Menü" : "Grubu daralt · Sürükleyerek taşı · Sağ tık: Menü"}
            onclick={() => toggleGroup(unit.key, folderId)}
            oncontextmenu={(e) => openGroupMenu(e, unit.key, unit.node.kind.name, folderId, colorIdx)}
            ondragstart={() => {
              groupDragKey = unit.key;
            }}
            ondragover={(e) => {
              if (!groupDragKey) return;
              e.preventDefault();
            }}
            ondrop={(e) => {
              e.preventDefault();
              if (!groupDragKey) return;
              e.stopPropagation();
              const draggedUnit = findGroupUnit(groupDragKey);
              if (draggedUnit?.kind === "folder" && draggedUnit.groupMeta?.persisted) {
                const draggedId = draggedUnit.groupMeta.folderId ?? draggedUnit.node.id;
                if (folderId && draggedId !== folderId) {
                  void commands.runCommand(`group.move=${draggedId}|${folderId}`).catch(() => {});
                }
              } else {
                const ids = groupTabIds(groupDragKey);
                const target = computeTabDrop(e.clientX, new Set(ids));
                for (const tid of ids) {
                  void tabDrag.move(tid, false, target.before);
                }
              }
              groupDragKey = null;
            }}
            ondragend={() => {
              groupDragKey = null;
            }}
          >
            {#if unit.groupMeta?.icon}
              <FavIcon
                image={favicons.image(unit.groupMeta.icon)}
                tone={favicons.tone(unit.groupMeta.icon)}
                size={13}
                lit
                fallback={Globe02Icon}
              />
            {/if}
            <span class="topbar-group-label">{groupLabel(unit.key, unit.node.kind.name)}</span>
            {#if collapsed && unit.groupMeta}
              <span class="topbar-group-count">{unit.groupMeta.count}</span>
            {/if}
          </button>
        {:else if !hiddenUnits.has(unit.key)}
          {#each unitTabs(unit) as tab (tab.id)}
            {@const active = tab.id === activeId}
            {@const closable = !tabs.loneNewTab(tab.id)}
            {@const colorIdx = unit.kind === "tab" ? unit.groupColorIndex : undefined}
            <div
              class={[
                "topbar-tab",
                colorIdx !== undefined ? `topbar-tab-grouped aether-tint-${colorIdx}` : "",
              ].join(" ")}
              role="tab"
              tabindex={active ? 0 : -1}
              aria-selected={active}
              data-topbar-tab={tab.id}
              data-parent-group={unit.kind === "tab"
                ? unit.node.parent_id
                : unit.tabs.find((entry) => entry.tab.id === tab.id)?.node.parent_id}
              data-group-last={(unit.kind === "tab" && unit.groupLast) || undefined}
              data-drop-before={tabDropBefore === tab.id || undefined}
              data-active={active || undefined}
              ondragover={(e) => {
                if (!groupDragKey) return;
                e.preventDefault();
              }}
              ondrop={(e) => {
                e.preventDefault();
                if (!groupDragKey) return;
                e.stopPropagation();
                const draggedUnit = findGroupUnit(groupDragKey);
                if (draggedUnit?.kind === "folder" && draggedUnit.groupMeta?.persisted) {
                  const draggedId = draggedUnit.groupMeta.folderId ?? draggedUnit.node.id;
                  const targetRoot = rootIdForDrop(tab.id);
                  if (targetRoot !== draggedId) {
                    void commands.runCommand(`group.move=${draggedId}|${targetRoot}`).catch(() => {});
                  }
                } else {
                  const ids = groupTabIds(groupDragKey);
                  if (!ids.includes(tab.id)) {
                    for (const tid of ids) {
                      void tabDrag.move(tid, false, tab.id);
                    }
                  }
                }
                groupDragKey = null;
              }}
              data-zephium-tab-id={tab.id}
              data-zephium-tab-url={tab.url ?? ""}
              data-zephium-projection-revision={tab.projection_revision}
              title={tab.title || m.untitled_tab()}
              onpointerdown={(e) => drag.down(e, tab.id)}
              onpointermove={(e) => drag.move(e)}
              onpointerup={(e) => drag.up(e)}
              onpointercancel={(e) => drag.cancel(e)}
              onclick={() => selectTab(tab.id)}
              onmouseup={(e) => handleTabMouseUp(e, tab.id, closable)}
              oncontextmenu={(e) => {
                e.preventDefault();
                drag.abandon();
                tabs.openTabMenu(tab.id, e.clientX, e.clientY);
              }}
              onkeydown={(e) => {
                if (e.target !== e.currentTarget) return;
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onSelect(tab.id);
                }
              }}
            >
              <span class="topbar-tab-icon">
                <FavIcon
                  image={favicons.image(tab.icon)}
                  tone={favicons.tone(tab.icon)}
                  loading={tab.loading}
                  size={15}
                  lit={active}
                  fallback={Globe02Icon}
                />
              </span>
              <span class="topbar-tab-title" data-zephium-tab-label>
                {tab.title || m.untitled_tab()}
              </span>
              {#if tab.audio}
                <button
                  type="button"
                  class="topbar-tab-audio"
                  title={tab.audio.muted ? m.tab_unmute() : m.tab_mute()}
                  aria-label={tab.audio.muted ? m.tab_unmute() : m.tab_mute()}
                  aria-pressed={tab.audio.muted}
                  onpointerdown={(e) => e.stopPropagation()}
                  onclick={(e) => {
                    e.stopPropagation();
                    void tabs.setMuted(tab.id, !tab.audio?.muted);
                  }}
                >
                  <Icon icon={tab.audio.muted ? VolumeOffIcon : VolumeHighIcon} size={12} />
                </button>
              {/if}
              {#if closable}
                <button
                  type="button"
                  class="topbar-tab-close"
                  title={m.close_named_tab({ title: tab.title || m.untitled_tab() })}
                  aria-label={m.close_named_tab({ title: tab.title || m.untitled_tab() })}
                  onpointerdown={(e) => e.stopPropagation()}
                  onclick={(e) => {
                    e.stopPropagation();
                    tabs.close(tab.id);
                  }}
                >
                  <Icon icon={Cancel01Icon} size={11} strokeWidth={2} />
                </button>
              {/if}
            </div>
          {/each}
        {/if}
      {/each}
    </div>
    {#if hasTabOverflow}
      <button
        type="button"
        class="topbar-strip-scroll"
        disabled={!canScrollRight}
        aria-label="Sekmeleri sağa kaydır"
        title="Sekmeleri sağa kaydır"
        onclick={() => scrollTabStripBy(262)}
      >
        <Icon icon={ArrowRight01Icon} size={13} strokeWidth={2} />
      </button>
    {/if}
    <button
      type="button"
      class="topbar-newtab"
      title="Yeni Sekme"
      aria-label="Yeni Sekme"
      onclick={() => tabs.open()}
    >
      <Icon icon={PlusSignIcon} size={15} />
    </button>
    <div class="topbar-drag-spacer" data-tauri-drag-region></div>
  </div>

  <!-- Row 2: Navigation + Address Bar + Extensions + Sidebar Toggle + Settings -->
  <div class="topbar-nav-row">
    <div class="topbar-nav-group">
      <button
        type="button"
        class="topbar-icon-btn"
        disabled={!activeTab?.can_go_back}
        title="Geri"
        aria-label="Geri"
        onclick={() => tabs.backActive()}
      >
        <Icon icon={ArrowLeft01Icon} size={16} />
      </button>
      <button
        type="button"
        class="topbar-icon-btn"
        disabled={!activeTab?.can_go_forward}
        title="İleri"
        aria-label="İleri"
        onclick={() => tabs.forwardActive()}
      >
        <Icon icon={ArrowRight01Icon} size={16} />
      </button>
      <button
        type="button"
        class="topbar-icon-btn"
        title="Yenile"
        aria-label="Yenile"
        onclick={() => tabs.reloadActive()}
      >
        <Icon icon={RefreshIcon} size={15} />
      </button>
    </div>

    <div class="topbar-address">
      <AddressField compact={false}>
        {#snippet trailing(page)}
          <UtilityTray
            label={page === null
              ? m.utilities()
              : page.warning
                ? m.site_info_label_status({ status: page.warning })
                : m.site_info_label()}
            warning={page?.warning}
            onopen={() => {
              utilityOpen = true;
              clearTimeout(linger);
            }}
            onclose={() => {
              utilityOpen = false;
            }}
          >
            {#snippet children(open)}
              {#snippet siteHead(name: string | null, control?: Snippet)}
                <SiteHead {page} label={name}>{@render control?.()}</SiteHead>
              {/snippet}
              <BlockerShield {open} head={page ? siteHead : undefined} />
              <ExtensionsSection />
              <SiteDetails {page} {open} />
            {/snippet}
          </UtilityTray>
        {/snippet}
      </AddressField>
    </div>

    <div class="topbar-nav-group">
      {#if updateReady || updateBusy}
        <button
          type="button"
          class="topbar-update-pill"
          disabled={updateBusy}
          title="Güncelleme hazır — sessizce kurmak ve Aether'i yeniden başlatmak için tıklayın"
          onclick={() => void updates.relaunch()}
        >
          <Icon icon={RefreshIcon} size={13} />
          <span>{updateBusy ? "Güncelleniyor…" : "Yeniden başlat ve güncelle"}</span>
        </button>
      {/if}
      <div class="topbar-pinned-wrap">
        <PinnedExtensions alwaysVisible />
      </div>
      <Disclosure
        label="Eklentiler"
        triggerTitle="Eklentiler"
        triggerClass="topbar-icon-btn"
        panelClass="utilities-panel topbar-floating-panel sidebar-softens"
        align="end"
        onopen={() => {
          extOpen = true;
          clearTimeout(linger);
        }}
        onclose={() => {
          extOpen = false;
        }}
      >
        {#snippet trigger()}
          <Icon icon={PuzzleIcon} size={15} />
        {/snippet}
        <div class="topbar-ext-popup">
          <ExtensionsSection />
        </div>
      </Disclosure>
      <Disclosure
        label="İndirilenler"
        triggerTitle="İndirilenler"
        triggerClass="topbar-icon-btn"
        panelClass="topbar-dl-panel topbar-floating-panel sidebar-softens"
        align="end"
        onopen={() => {
          dlOpen = true;
          dlUnseenCompleted = false;
          clearTimeout(linger);
        }}
        onclose={() => {
          dlOpen = false;
        }}
      >
        {#snippet trigger()}
          <span class="topbar-dl-trigger">
            <Icon icon={Download04Icon} size={15} />
            {#if dlActive}
              <span class="topbar-dl-dot topbar-dl-dot-active" aria-hidden="true"></span>
            {:else if dlUnseenCompleted}
              <span class="topbar-dl-dot topbar-dl-dot-done" aria-hidden="true"></span>
            {/if}
          </span>
        {/snippet}
        <DownloadsPopover
          profile={tabs.profile()?.id ?? ""}
          open={dlOpen}
          onStatusChange={(s) => {
            dlActive = s.active;
            dlUnseenCompleted = s.unseenCompleted;
          }}
          onShowAll={() => void surface.open("downloads")}
        />
      </Disclosure>
      <button
        type="button"
        class="topbar-icon-btn"
        data-pinned={topPinned || undefined}
        title={topPinned ? "Üst çubuğu otomatik gizle" : "Üst çubuğu sabitle"}
        aria-label={topPinned ? "Üst çubuğu otomatik gizle" : "Üst çubuğu sabitle"}
        onclick={toggleTopPin}
      >
        <Icon icon={topPinned ? PinIcon : PinOffIcon} size={15} />
      </button>
      <button
        type="button"
        class="topbar-icon-btn"
        title="Sol Kenar Çubuğuna Geç"
        aria-label="Sol Kenar Çubuğuna Geç"
        onclick={switchToSidebar}
      >
        <Icon icon={SidebarLeftIcon} size={16} />
      </button>
      <button
        type="button"
        class="topbar-icon-btn"
        title="Ayarlar"
        aria-label="Ayarlar"
        onclick={onSettings}
      >
        <Icon icon={Settings02Icon} size={16} />
      </button>
      <ToolShelf
        direction="down"
        align="end"
        triggerClass="topbar-icon-btn topbar-profile-btn"
        panelClass="shelf-stack topbar-floating-panel sidebar-softens"
        onopen={() => {
          profileOpen = true;
          clearTimeout(linger);
        }}
        onclose={() => {
          profileOpen = false;
        }}
      />
    </div>
  </div>

  <!-- Row 3: Incognito Controls OR Classic Bookmarks / Favorites Bar -->
  {#if incognito}
    <div class="topbar-private-row" role="group" aria-label={m.private_title()}>
      <span class="topbar-private-badge">
        <Icon icon={IncognitoIcon} size={14} />
        <span>{m.private_title()}</span>
      </span>
      <span class="topbar-private-hint">{m.private_explain()}</span>
      <div class="topbar-private-actions">
        {#if regularProfileName}
          <button
            type="button"
            class="topbar-private-btn"
            title={m.private_back_hint({ name: regularProfileName })}
            onclick={() => void commands.runCommand("window.showRegular").catch(() => {})}
          >
            <Icon icon={ArrowLeft02Icon} size={13} />
            <span>{m.private_back({ name: regularProfileName })}</span>
          </button>
        {/if}
        <button
          type="button"
          class="topbar-private-btn topbar-private-btn-danger"
          title={m.private_close_hint()}
          onclick={() => void commands.runCommand("window.closePrivate").catch(() => {})}
        >
          <Icon icon={Cancel01Icon} size={13} />
          <span>{m.private_close()}</span>
        </button>
      </div>
    </div>
  {:else}
  <div
    bind:this={bookmarksEl}
    class="topbar-bookmarks-row"
    aria-label="Sık Kullanılanlar"
    data-essentials-drop
    data-over={tabDrag.overEssentials()}
    data-drop-end={(bmDrag?.active && bmDrag.dropAtEnd) || undefined}
  >
    {#if pinnedTabs.length === 0}
      <span class="topbar-bookmarks-empty">Sık kullanılanlara eklemek için bir sekmeyi buraya sürükle</span>
    {:else}
      {#each pinnedTabs as tab (tab.id)}
        {@const active = tab.id === activeId}
        {@const draggingThis = bmDrag?.active && bmDrag.id === tab.id}
        {@const dropBeforeThis = bmDrag?.active && bmDrag.dropBefore === tab.id}
        <button
          type="button"
          class="topbar-bookmark-item"
          data-bookmark-item={tab.id}
          data-active={active || undefined}
          data-dragging={draggingThis || undefined}
          data-drop-before={dropBeforeThis || undefined}
          data-zephium-tab-id={tab.id}
          data-zephium-tab-url={tab.url ?? ""}
          data-zephium-projection-revision={tab.projection_revision}
          title={tab.title || tab.url || m.untitled_tab()}
          onclick={() => openBookmarkInCurrent(tab)}
          onpointerdown={(e) => handleBookmarkPointerDown(e, tab.id)}
          onpointermove={handleBookmarkPointerMove}
          onpointerup={handleBookmarkPointerUp}
          onpointercancel={handleBookmarkPointerCancel}
          onmousedown={handleBookmarkMouseDown}
          onmouseup={(e) => handleBookmarkMouseUp(e, tab)}
          oncontextmenu={(e) => {
            e.preventDefault();
            bmDrag = null;
            tabs.openTabMenu(tab.id, e.clientX, e.clientY);
          }}
        >
          <FavIcon
            image={favicons.image(tab.icon)}
            tone={favicons.tone(tab.icon)}
            loading={tab.loading}
            size={14}
            lit
            fallback={Globe02Icon}
          />
          <span class="topbar-bookmark-label" data-zephium-tab-label>{bookmarkName(tab)}</span>
          {#if tab.audio}
            <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
            <span
              class="topbar-bookmark-audio"
              role="button"
              tabindex="-1"
              title="Arka plandaki sesi/videoyu durdur"
              onclick={(e) => {
                e.stopPropagation();
                tabs.close(tab.id);
              }}
            >
              <Icon icon={tab.audio.muted ? VolumeOffIcon : VolumeHighIcon} size={11} />
            </span>
          {/if}
        </button>
      {/each}
    {/if}
  </div>
  {/if}
</div>

{#if drag.ghost !== null}
  {@const held = tabs.tabs().find((tab) => tab.id === drag.ghost?.id)}
  <DragMark
    x={drag.ghost.x}
    y={drag.ghost.y}
    image={favicons.image(held?.icon)}
    tone={favicons.tone(held?.icon)}
    title={held?.title}
  />
{:else if bmDrag?.active}
  {@const held = pinnedTabs.find((tab) => tab.id === bmDrag?.id)}
  <DragMark
    x={bmDrag.x}
    y={bmDrag.y}
    image={favicons.image(held?.icon)}
    tone={favicons.tone(held?.icon)}
    title=""
  />
{/if}

{#if spaceOpen && !profiles.inPrivate()}
  <div
    bind:this={spacePopoverEl}
    class="topbar-space-popover"
    role="dialog"
    aria-label="Alanlar ve Özel Alan"
    style:left="{spacePopoverPos.x}px"
    style:top="{spacePopoverPos.y}px"
  >
    {#if editingSpace !== null}
      {#key editingSpace.id}
        {#await loadSpaceEditor() then { default: SpaceEditor }}
          <SpaceEditor
            space={editingSpace}
            fresh={editingSpaceFresh}
            deletable={allSpaces.length > 1}
            onclose={(done) => {
              editingSpace = null;
              editingSpaceFresh = false;
              if (done) {
                closeTopSpaceMenu();
              }
            }}
          />
        {/await}
      {/key}
    {:else}
      {#await loadSpaceSwitcher() then { default: SpaceSwitcher }}
        <SpaceSwitcher
          spaces={allSpaces}
          active={activeSpace?.id ?? null}
          open={spaceOpen}
          onchoose={(id) => {
            void tabs.switchSpace(id);
            closeTopSpaceMenu();
          }}
          onedit={(space, rename) => {
            editingSpace = space;
            editingSpaceFresh = Boolean(rename);
          }}
          onnew={() => {
            void commands.runCommand("space.new");
            closeTopSpaceMenu();
          }}
          ondone={() => {
            closeTopSpaceMenu();
          }}
        />
      {/await}
    {/if}
  </div>
{/if}

{#if stripMenu}
  <div
    class="topbar-ctx-menu"
    role="menu"
    style:left="{stripMenu.x}px"
    style:top="{stripMenu.y}px"
  >
    <button
      type="button"
      class="topbar-ctx-item"
      role="menuitem"
      onclick={() => {
        closeTopMenus();
        void commands.runCommand("tab.new");
      }}
    >
      Yeni Sekme
    </button>
    <button
      type="button"
      class="topbar-ctx-item"
      role="menuitem"
      onclick={() => {
        closeTopMenus();
        void commands.runCommand("tab.reopen");
      }}
    >
      Kapatılan Son Sekmeyi Aç
    </button>
    <button
      type="button"
      class="topbar-ctx-item"
      role="menuitem"
      onclick={() => {
        closeTopMenus();
        void commands.runCommand("nav.reload");
      }}
    >
      Aktif Sekmeyi Yenile
    </button>
  </div>
{/if}

{#if groupMenu}
  {@const gm = groupMenu}
  {@const isCollapsed = isGroupCollapsed(gm.key)}
  <div
    class="topbar-ctx-menu"
    role="menu"
    style:left="{gm.x}px"
    style:top="{gm.y}px"
  >
    {#if renamingGroup}
      <form
        class="topbar-ctx-rename"
        onsubmit={(e) => {
          e.preventDefault();
          saveGroupRename();
        }}
      >
        <input
          type="text"
          class="topbar-ctx-input"
          bind:value={renameGroupDraft}
          placeholder="Grup adı…"
          {@attach (input) => input.focus()}
        />
        <button type="submit" class="topbar-ctx-save">Kaydet</button>
      </form>
    {:else}
      {#if gm.folderId}
        <div class="topbar-ctx-colors" role="group" aria-label="Grup rengi">
          {#each GROUP_COLORS as swatch (swatch.index)}
            <button
              type="button"
              class="topbar-ctx-swatch"
              class:selected={gm.colorIndex === swatch.index}
              style:background={swatch.hex}
              title={swatch.label}
              aria-label={swatch.label}
              onclick={() => setGroupColor(gm.folderId!, swatch.index)}
            ></button>
          {/each}
        </div>
        <div class="topbar-ctx-sep"></div>
      {/if}
      <button
        type="button"
        class="topbar-ctx-item"
        role="menuitem"
        onclick={() => {
          toggleGroup(gm.key, gm.folderId);
          closeTopMenus();
        }}
      >
        {isCollapsed ? "Grubu Genişlet" : "Grubu Daralt"}
      </button>
      <button
        type="button"
        class="topbar-ctx-item"
        role="menuitem"
        onclick={() => {
          renamingGroup = true;
        }}
      >
        Grubu Yeniden Adlandır
      </button>
      <button
        type="button"
        class="topbar-ctx-item"
        role="menuitem"
        onclick={() => reloadGroupTabs(gm.key)}
      >
        Gruptaki Sekmeleri Yenile
      </button>
      {#if gm.folderId}
        <button
          type="button"
          class="topbar-ctx-item"
          role="menuitem"
          onclick={() => ungroupFolder(gm.folderId!)}
        >
          Grubu Dağıt
        </button>
      {/if}
      <div class="topbar-ctx-sep"></div>
      <button
        type="button"
        class="topbar-ctx-item danger"
        role="menuitem"
        onclick={() => closeGroupTabs(gm.key, gm.folderId)}
      >
        Grubu Kapat
      </button>
    {/if}
  </div>
{/if}

<style>
  .aether-topbar {
    display: flex;
    flex-direction: column;
    flex: none;
    height: 108px;
    gap: 3px;
    padding: 0 2px 3px;
    user-select: none;
  }

  .aether-topbar[data-hidden] {
    position: fixed;
    top: 8px;
    inset-inline: 8px;
    z-index: 30;
    height: auto;
    padding: 4px 6px 5px;
    border-radius: var(--content-radius-windows, 12px);
    background: var(--sidebar-card, rgba(22, 26, 36, 0.96));
    border: 1px solid rgba(255, 255, 255, 0.1);
    box-shadow: var(--shadow-overlay, 0 14px 40px rgba(0, 0, 0, 0.48));
    translate: 0 calc(-100% - 24px);
    pointer-events: none;
  }

  .aether-topbar[data-hidden][data-armed] {
    transition: translate var(--motion-page, 320ms) var(--ease-emphasized, cubic-bezier(0.22, 1, 0.36, 1));
  }

  .aether-topbar[data-hidden][data-peek] {
    translate: 0 0;
    pointer-events: auto;
  }

  .topbar-ext-popup {
    min-width: 240px;
    padding: 4px 0;
  }

  .topbar-update-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 26px;
    padding: 0 10px;
    border: 1px solid rgba(52, 211, 153, 0.45);
    border-radius: 999px;
    background: rgba(16, 185, 129, 0.18);
    color: #6ee7b7;
    font-size: 11.5px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
    transition: background-color 120ms ease, border-color 120ms ease;
  }

  .topbar-update-pill:hover:not(:disabled) {
    background: rgba(16, 185, 129, 0.3);
    border-color: rgba(52, 211, 153, 0.75);
    color: #ecfdf5;
  }

  .topbar-update-pill:disabled {
    opacity: 0.65;
    cursor: default;
  }

  .topbar-tabs-row {
    display: flex;
    align-items: center;
    height: 36px;
    gap: 4px;
    min-width: 0;
  }

  .aether-topbar[data-windows] .topbar-tabs-row {
    padding-inline-end: 138px;
  }

  .topbar-tab-strip {
    --fade-l: black;
    --fade-r: black;
    display: flex;
    align-items: center;
    gap: 3px;
    flex: 0 1 auto;
    min-inline-size: 0;
    max-inline-size: 100%;
    overflow-x: auto;
    overflow-y: hidden;
    scroll-padding-inline: 4px;
    scrollbar-width: none;
    mask-image: linear-gradient(to right, var(--fade-l) 0, black 14px, black calc(100% - 14px), var(--fade-r) 100%);
  }

  .topbar-tab-strip[data-overflow-left] {
    --fade-l: transparent;
  }

  .topbar-tab-strip[data-overflow-right] {
    --fade-r: transparent;
  }

  .topbar-strip-scroll {
    display: grid;
    place-items: center;
    flex: none;
    inline-size: 22px;
    block-size: 26px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-control-compact);
    background: var(--row-hover);
    color: var(--color-muted);
    cursor: pointer;
    transition:
      background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);
  }

  .topbar-strip-scroll:hover {
    background: var(--row-pressed);
    color: var(--color-text);
  }

  .topbar-strip-scroll:disabled {
    visibility: hidden;
  }

  .topbar-tab-strip::-webkit-scrollbar {
    display: none;
  }

  .topbar-group-chip[data-drop-inside] {
    outline: 2px solid currentColor;
  }

  .topbar-tab-strip[data-drop-end]::after {
    content: "";
    flex: none;
    width: 2px;
    height: 18px;
    border-radius: 2px;
    background: #38bdf8;
  }

  .topbar-group-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex: none;
    height: 26px;
    padding: 0 9px;
    margin-inline-start: 2px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 8px;
    background: var(--group-bg, rgba(110, 145, 190, 0.22));
    color: var(--color-text);
    font-size: 12px;
    font-weight: 640;
    cursor: pointer;
    transition: background-color 120ms ease, opacity 120ms ease;
  }

  .topbar-group-chip:hover {
    background: var(--group-bg-hover, rgba(110, 145, 190, 0.3));
  }

  .topbar-group-label {
    max-width: 110px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .topbar-group-count {
    padding: 0 5px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.12);
    font-size: 10.5px;
    font-variant-numeric: tabular-nums;
  }

  .topbar-tab {
    position: relative;
    display: flex;
    align-items: center;
    gap: 6px;
    box-sizing: border-box;
    block-size: 32px;
    min-inline-size: 128px;
    max-inline-size: 200px;
    flex: 1 1 185px;
    scroll-margin-inline: 6px;
    overflow: hidden;
    padding-block: 0;
    padding-inline: 8px 6px;
    border: 0;
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--color-label-secondary);
    font-size: 12.5px;
    cursor: default;
    transition:
      background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);
  }

  .topbar-tab-grouped {
    background: var(--group-bg, rgba(110, 145, 190, 0.12));
    box-shadow: inset 0 -2px 0 rgba(255, 255, 255, 0.14);
  }

  .topbar-tab:hover {
    background: var(--row-hover);
    color: var(--color-text);
  }

  .topbar-tab[data-active] {
    background: color-mix(in srgb, var(--color-accent) 18%, var(--color-float));
    color: var(--color-text);
    box-shadow: inset 0 0 0 1px var(--color-accent-soft);
  }

  .topbar-group-chip[data-drop-before],
  .topbar-tab[data-drop-before] {
    box-shadow: inset 2px 0 0 var(--color-accent);
  }

  .topbar-tab[data-active]::after {
    content: "";
    position: absolute;
    inset-inline: 10px;
    inset-block-end: 0;
    block-size: 3px;
    border-radius: var(--radius-capsule);
    background: var(--color-accent);
    pointer-events: none;
  }

  .topbar-tab-icon {
    display: grid;
    place-items: center;
    flex: none;
  }

  .topbar-tab-title {
    flex: 1;
    min-inline-size: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .topbar-tab-audio {
    display: grid;
    place-items: center;
    flex: none;
    inline-size: 24px;
    block-size: 24px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-control-compact);
    background: transparent;
    color: var(--color-accent);
    cursor: pointer;
  }

  .topbar-tab-audio:hover {
    background: var(--row-pressed);
  }

  .topbar-tab-close {
    display: grid;
    place-items: center;
    flex: none;
    inline-size: 24px;
    block-size: 24px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-control-compact);
    background: transparent;
    color: var(--color-muted);
    cursor: default;
    transition:
      background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);
  }

  .topbar-tab-close:hover {
    background: var(--row-pressed);
    color: var(--color-text);
  }

  .topbar-tab:focus-visible,
  .topbar-tab-audio:focus-visible,
  .topbar-tab-close:focus-visible,
  .topbar-strip-scroll:focus-visible {
    outline: 2px solid var(--color-accent);
    outline-offset: -2px;
  }

  @media (prefers-reduced-motion: reduce) {
    .topbar-tab,
    .topbar-tab-audio,
    .topbar-tab-close,
    .topbar-strip-scroll {
      transition: none;
    }
  }

  @media (forced-colors: active) {
    .topbar-tab[data-active] {
      background: Canvas;
      outline: 2px solid Highlight;
      outline-offset: -2px;
    }

    .topbar-tab[data-active]::after {
      background: Highlight;
      forced-color-adjust: none;
    }
  }

  .topbar-newtab {
    display: grid;
    place-items: center;
    flex: none;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--color-label-secondary);
    cursor: default;
    transition: background-color 120ms ease, color 120ms ease;
  }

  .topbar-newtab:hover {
    background: var(--row-hover, rgba(255, 255, 255, 0.08));
    color: var(--color-text);
  }

  .topbar-drag-spacer {
    flex: 1 0 12px;
    min-inline-size: 12px;
    block-size: 100%;
  }

  .topbar-bookmark-audio {
    display: inline-grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: rgba(56, 189, 248, 0.22);
    color: #38bdf8;
    flex: none;
  }

  .topbar-bookmark-audio:hover {
    background: rgba(239, 68, 68, 0.25);
    color: #f87171;
  }

  .topbar-space-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
    height: 28px;
    max-width: 132px;
    padding: 0 9px;
    margin-inline-start: 4px;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 8px;
    background: rgba(255, 255, 255, 0.05);
    color: var(--color-text);
    font-size: 12px;
    font-weight: 560;
    cursor: pointer;
    transition: background-color 120ms ease, border-color 120ms ease;
  }

  .topbar-space-chip:hover {
    background: rgba(255, 255, 255, 0.1);
  }

  .topbar-space-chip.in-vault {
    background: rgba(99, 102, 241, 0.22);
    border-color: rgba(129, 140, 248, 0.45);
    color: #e0e7ff;
  }

  .topbar-space-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .topbar-space-popover {
    position: fixed;
    z-index: 1250;
    width: 248px;
    padding: 8px;
    border-radius: 12px;
    background: var(--color-surface, #1b1d23);
    border: 1px solid rgba(255, 255, 255, 0.14);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.48);
  }

  .topbar-ctx-menu {
    position: fixed;
    z-index: 1200;
    min-width: 204px;
    padding: 5px;
    border-radius: 10px;
    background: color-mix(in srgb, var(--color-surface, #1b1d23) 96%, transparent);
    border: 1px solid rgba(255, 255, 255, 0.14);
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.42);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .topbar-ctx-item {
    display: flex;
    align-items: center;
    width: 100%;
    padding: 6px 10px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--color-text);
    font-size: 12.5px;
    text-align: left;
    cursor: default;
  }

  .topbar-ctx-item:hover {
    background: var(--row-hover, rgba(255, 255, 255, 0.1));
  }

  .topbar-ctx-item.danger {
    color: #f87171;
  }

  .topbar-ctx-item.danger:hover {
    background: rgba(239, 68, 68, 0.16);
  }

  .topbar-ctx-colors {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding: 6px 8px;
  }

  .topbar-ctx-swatch {
    width: 18px;
    height: 18px;
    border-radius: 999px;
    border: 2px solid transparent;
    padding: 0;
    cursor: pointer;
    transition: transform 0.12s ease, border-color 0.12s ease;
  }

  .topbar-ctx-swatch:hover {
    transform: scale(1.15);
  }

  .topbar-ctx-swatch.selected {
    border-color: #ffffff;
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.35);
  }

  .topbar-ctx-sep {
    height: 1px;
    margin: 3px 6px;
    background: rgba(255, 255, 255, 0.1);
  }

  .topbar-ctx-rename {
    display: flex;
    gap: 4px;
    padding: 4px;
  }

  .topbar-ctx-input {
    flex: 1;
    min-width: 0;
    height: 26px;
    padding: 0 8px;
    border-radius: 6px;
    border: 1px solid rgba(255, 255, 255, 0.18);
    background: rgba(0, 0, 0, 0.25);
    color: var(--color-text);
    font-size: 12px;
    outline: none;
  }

  .topbar-ctx-save {
    height: 26px;
    padding: 0 8px;
    border: 0;
    border-radius: 6px;
    background: rgba(56, 189, 248, 0.24);
    color: #e0f2fe;
    font-size: 11.5px;
    cursor: pointer;
  }

  .topbar-nav-row {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 36px;
  }

  .topbar-nav-group {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: none;
  }

  .topbar-pinned-wrap {
    display: flex;
    align-items: center;
    flex: none;
  }

  :global(.aether-topbar .topbar-pinned-wrap:has(.pins)::after) {
    content: "";
    width: 1px;
    height: 16px;
    background: rgba(255, 255, 255, 0.14);
    margin-inline: 3px;
    flex: none;
  }

  :global(.aether-topbar .topbar-pinned-wrap .pins) {
    gap: 4px;
  }

  :global(.aether-topbar .topbar-pinned-wrap .pin) {
    inline-size: 30px;
    block-size: 30px;
    border-radius: 8px;
  }

  :global(.aether-topbar .topbar-icon-btn) {
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    padding: 0;
    border: 0;
    border-radius: 8px;
    flex: none;
    background: transparent;
    color: var(--color-label-secondary);
    cursor: default;
    transition: background-color 120ms ease, color 120ms ease;
  }

  :global(.aether-topbar .topbar-icon-btn:hover:not(:disabled)),
  :global(.aether-topbar .topbar-icon-btn[data-state="open"]) {
    background: var(--row-hover, rgba(255, 255, 255, 0.08));
    color: var(--color-text);
  }

  :global(.aether-topbar .topbar-icon-btn:active:not(:disabled)) {
    background: var(--row-pressed, rgba(255, 255, 255, 0.14));
  }

  :global(.aether-topbar .topbar-icon-btn:disabled) {
    opacity: 0.35;
  }

  :global(.aether-topbar .topbar-icon-btn[data-pinned]) {
    color: #38bdf8;
  }

  :global(.aether-topbar .topbar-dl-panel) {
    width: 320px;
    max-width: calc(100vw - 24px);
  }

  .topbar-dl-trigger {
    position: relative;
    display: inline-grid;
    place-items: center;
  }

  .topbar-dl-dot {
    position: absolute;
    top: -3px;
    right: -3px;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #38bdf8;
    box-shadow: 0 0 0 1.5px var(--color-surface, #1c1f26);
    pointer-events: none;
  }

  .topbar-dl-dot-active {
    animation: topbar-dl-pulse 1.3s ease-in-out infinite;
  }

  .topbar-dl-dot-done {
    background: #38bdf8;
    box-shadow:
      0 0 0 1.5px var(--color-surface, #1c1f26),
      0 0 6px rgba(56, 189, 248, 0.75);
  }

  @keyframes topbar-dl-pulse {
    0%,
    100% {
      transform: scale(1);
      box-shadow:
        0 0 0 1.5px var(--color-surface, #1c1f26),
        0 0 0 0 rgba(56, 189, 248, 0.65);
    }
    50% {
      transform: scale(1.12);
      box-shadow:
        0 0 0 1.5px var(--color-surface, #1c1f26),
        0 0 0 4px rgba(56, 189, 248, 0);
    }
  }

  .topbar-address {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
  }

  .topbar-address :global(form) {
    width: 100%;
    padding-bottom: 0 !important;
    margin: 0 !important;
  }

  .topbar-address :global(.field) {
    margin: 0 !important;
  }

  :global(.aether-topbar .topbar-floating-panel) {
    background: var(--color-float, #23262e) !important;
    backdrop-filter: none !important;
    border: 1px solid rgba(255, 255, 255, 0.1);
  }

  /* Row 3: Classic Bookmarks Bar */
  .topbar-bookmarks-row {
    display: flex;
    align-items: center;
    gap: 4px;
    height: 28px;
    padding-inline: 4px;
    border-radius: 8px;
    overflow-x: auto;
    scrollbar-width: none;
    transition: box-shadow 140ms ease, background-color 140ms ease;
  }

  .topbar-bookmarks-row[data-over="true"] {
    background: rgba(56, 189, 248, 0.1);
    box-shadow: inset 0 0 0 1.5px rgba(56, 189, 248, 0.5);
  }

  .topbar-bookmarks-row::-webkit-scrollbar {
    display: none;
  }

  .topbar-bookmarks-empty {
    font-size: 11.5px;
    color: var(--color-muted);
    padding-inline: 6px;
    opacity: 0.7;
  }

  .topbar-bookmark-item {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
    height: 24px;
    max-width: 150px;
    padding: 0 8px;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: var(--color-label-secondary);
    font-size: 12px;
    cursor: default;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .topbar-bookmark-item:hover {
    background: var(--row-hover, rgba(255, 255, 255, 0.08));
    color: var(--color-text);
  }

  .topbar-bookmark-item[data-active] {
    background: var(--row-active, rgba(255, 255, 255, 0.11));
    color: var(--color-text);
  }

  .topbar-bookmark-item[data-dragging] {
    opacity: 0.35;
  }

  .topbar-bookmark-item[data-drop-before] {
    box-shadow: inset 2px 0 0 #38bdf8;
  }

  .topbar-bookmarks-row[data-drop-end]::after {
    content: "";
    flex: none;
    width: 2px;
    height: 16px;
    border-radius: 2px;
    background: #38bdf8;
  }

  .topbar-bookmark-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .topbar-private-row {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 28px;
    padding-inline: 6px;
    border-radius: 8px;
    background: rgba(139, 92, 246, 0.14);
    border: 1px solid rgba(139, 92, 246, 0.28);
  }

  .topbar-private-badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    font-weight: 600;
    color: #e9d5ff;
    white-space: nowrap;
  }

  .topbar-private-hint {
    font-size: 11.5px;
    color: rgba(226, 232, 240, 0.72);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .topbar-private-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-inline-start: auto;
    flex: none;
  }

  .topbar-private-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 9px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 7px;
    background: rgba(255, 255, 255, 0.08);
    color: #f8fafc;
    font-size: 11.5px;
    font-weight: 550;
    cursor: pointer;
    white-space: nowrap;
    transition: background-color 110ms ease, border-color 110ms ease;
  }

  .topbar-private-btn:hover {
    background: rgba(255, 255, 255, 0.16);
  }

  .topbar-private-btn-danger {
    border-color: rgba(248, 113, 113, 0.35);
    background: rgba(239, 68, 68, 0.18);
    color: #fecaca;
  }

  .topbar-private-btn-danger:hover {
    background: rgba(239, 68, 68, 0.32);
    color: #fff;
  }
</style>
