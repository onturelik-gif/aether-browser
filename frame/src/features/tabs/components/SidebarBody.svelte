<script lang="ts">
  import * as m from "$shared/i18n/messages";
  import { rememberScroll } from "$shared/ui/scroll-memory";
  import { Add01Icon } from "@hugeicons/core-free-icons";
  import { tabs } from "$domain/tabs";
  import { uiCommands as ui } from "$domain/ui-commands";
  import { preferences } from "$domain/preferences";
  import { commands } from "$shared/ipc/bindings";
  import Icon from "$shared/ui/Icon";
  import type { SidebarEntry } from "../lib/sidebar-model";
  import TabList from "./TabList.svelte";
  import TabSelectionBar from "./TabSelectionBar.svelte";
  import { TabSelection } from "../lib/tab-selection.svelte";
  import SpaceBar from "./SpaceBar.svelte";
  import SpacePeek from "./SpacePeek.svelte";
  import { remember } from "../lib/space-memory";
  import { arrive, spaceSwipe, stepSpace } from "../lib/space-swipe";
  import { openOnBackgroundMiddleClick } from "../lib/middle-click";
  import { untrack, type Snippet } from "svelte";

  let {
    pinned,
    today,
    splitting,
    onSelect,
    extras,
  }: {
    pinned: SidebarEntry[];
    today: SidebarEntry[];
    splitting: boolean;
    onSelect: (id: string) => void;
    /** Set beside the way to open a tab: pinned extensions. */
    extras?: Snippet;
  } = $props();

  const selection = new TabSelection();
  const backgroundClick = openOnBackgroundMiddleClick(tabs.open);
  export function clearSelection() {
    selection.clear();
  }

  let pinnedOrder = $state.raw<string[]>([]);
  let todayOrder = $state.raw<string[]>([]);
  const rangeOrder = $derived([...pinnedOrder, ...todayOrder]);
  let spacePanelOpen = $state(false);

  type NewTabPos = "top" | "bottom" | number;

  function parseNewTabPos(raw: string): NewTabPos {
    if (raw === "top" || raw === "bottom") return raw;
    if (/^\d+$/.test(raw)) {
      const n = Number(raw);
      if (Number.isSafeInteger(n) && n >= 0) return n;
    }
    return "top";
  }

  let pendingNewTabPos = $state<NewTabPos | null>(null);
  const newTabPos = $derived<NewTabPos>(
    pendingNewTabPos ?? parseNewTabPos(preferences.value("sidebar.newtab-pos")),
  );
  let draggingNewTab = $state(false);
  let dropTargetPos = $state<NewTabPos | null>(null);
  let scrollerEl = $state<HTMLElement>();
  let newTabDragPointer: number | null = null;
  let newTabDragSlot: HTMLElement | null = null;
  let newTabDragStartY = 0;
  let swallowNewTabClick = false;

  function saveNewTabPos(pos: NewTabPos) {
    pendingNewTabPos = pos;
    void preferences.set("sidebar.newtab-pos", String(pos)).finally(() => {
      if (pendingNewTabPos === pos) pendingNewTabPos = null;
    });
  }

  function detachNewTabWindowListeners() {
    window.removeEventListener("pointermove", handleNewTabPointerMove);
    window.removeEventListener("pointerup", handleNewTabPointerUp);
    window.removeEventListener("pointercancel", handleNewTabPointerCancel);
  }

  function handleNewTabPointerDown(e: PointerEvent) {
    if (e.button !== 0 || !spaced) return;
    if (!(e.target instanceof Element) || !e.target.closest(".new-tab")) return;
    newTabDragPointer = e.pointerId;
    newTabDragSlot = e.currentTarget as HTMLElement;
    newTabDragStartY = e.clientY;
    swallowNewTabClick = false;
    window.addEventListener("pointermove", handleNewTabPointerMove);
    window.addEventListener("pointerup", handleNewTabPointerUp);
    window.addEventListener("pointercancel", handleNewTabPointerCancel);
  }

  function handleNewTabPointerMove(e: PointerEvent) {
    if (e.pointerId !== newTabDragPointer) return;
    if (!draggingNewTab && Math.abs(e.clientY - newTabDragStartY) > 6) {
      draggingNewTab = true;
      swallowNewTabClick = true;
      try {
        newTabDragSlot?.setPointerCapture(e.pointerId);
      } catch {}
    }
    if (draggingNewTab) {
      dropTargetPos = computeNewTabDrop(e.clientY);
    }
  }

  function handleNewTabPointerUp(e: PointerEvent) {
    if (e.pointerId !== newTabDragPointer) return;
    detachNewTabWindowListeners();
    if (newTabDragSlot?.hasPointerCapture(e.pointerId)) {
      newTabDragSlot.releasePointerCapture(e.pointerId);
    }
    newTabDragPointer = null;
    newTabDragSlot = null;
    if (draggingNewTab) {
      const finalPos = computeNewTabDrop(e.clientY);
      saveNewTabPos(finalPos);
      draggingNewTab = false;
      dropTargetPos = null;
      setTimeout(() => {
        swallowNewTabClick = false;
      }, 0);
    }
  }

  function handleNewTabPointerCancel(e: PointerEvent) {
    if (e.pointerId !== newTabDragPointer) return;
    detachNewTabWindowListeners();
    if (newTabDragSlot?.hasPointerCapture(e.pointerId)) {
      newTabDragSlot.releasePointerCapture(e.pointerId);
    }
    newTabDragPointer = null;
    newTabDragSlot = null;
    draggingNewTab = false;
    dropTargetPos = null;
    swallowNewTabClick = false;
  }

  $effect(() => () => {
    detachNewTabWindowListeners();
  });

  function computeNewTabDrop(clientY: number): NewTabPos {
    if (!scrollerEl) return "top";
    const todayItems = Array.from(
      scrollerEl.querySelectorAll<HTMLElement>(
        ".today-list-wrap [data-zephium-tab-id], .today-list-wrap li",
      ),
    );
    if (todayItems.length === 0) {
      const rect = scrollerEl.getBoundingClientRect();
      return clientY > rect.top + 44 ? "bottom" : "top";
    }
    for (let i = 0; i < todayItems.length; i++) {
      const rect = todayItems[i]!.getBoundingClientRect();
      if (clientY < rect.top + rect.height / 2) {
        return i === 0 ? "top" : i;
      }
    }
    return "bottom";
  }

  let todayWrapEl = $state<HTMLDivElement>();
  let linkDropIndicatorY = $state<number | null>(null);
  let linkDropBeforeId = $state<string | null>(null);

  function hasLinkDrag(dt: DataTransfer | null): boolean {
    if (!dt) return false;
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

  function computeSidebarLinkDrop(clientY: number) {
    if (!todayWrapEl) return { beforeId: null as string | null, y: null as number | null };
    const wrapRect = todayWrapEl.getBoundingClientRect();
    const rows = Array.from(todayWrapEl.querySelectorAll<HTMLElement>("[data-zephium-tab-id]"));
    if (rows.length === 0) return { beforeId: null, y: 4 };
    for (const row of rows) {
      const r = row.getBoundingClientRect();
      if (clientY < r.top + r.height / 2) {
        return {
          beforeId: row.dataset.zephiumTabId ?? null,
          y: Math.max(0, r.top - wrapRect.top),
        };
      }
    }
    const lastRect = rows[rows.length - 1]!.getBoundingClientRect();
    return { beforeId: null, y: Math.max(0, lastRect.bottom - wrapRect.top) };
  }

  function onTodayDragOver(e: DragEvent) {
    if (!hasLinkDrag(e.dataTransfer)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
    const res = computeSidebarLinkDrop(e.clientY);
    linkDropBeforeId = res.beforeId;
    linkDropIndicatorY = res.y;
  }

  function onTodayDragLeave(e: DragEvent) {
    const next = e.relatedTarget as Node | null;
    if (next && todayWrapEl?.contains(next)) return;
    linkDropBeforeId = null;
    linkDropIndicatorY = null;
  }

  function onTodayDrop(e: DragEvent) {
    const url = extractDroppedUrl(e.dataTransfer);
    const beforeId = linkDropBeforeId;
    linkDropBeforeId = null;
    linkDropIndicatorY = null;
    if (!url) return;
    e.preventDefault();
    e.stopPropagation();
    void commands.runCommand(`tab.openBg=${beforeId ?? ""}|${url}`).catch(() => {});
  }

  let lastSidebarDropSeq = 0;
  $effect(() => {
    const cmd = ui.uiCommand();
    if (!cmd.id.startsWith("linkDrag.drop=") || cmd.seq === lastSidebarDropSeq) return;
    lastSidebarDropSeq = cmd.seq;
    const payload = cmd.id.slice("linkDrag.drop=".length);
    const sep = payload.indexOf("|");
    if (sep === -1) return;
    const [xs, ys] = payload.slice(0, sep).split(",");
    const x = Number(xs);
    const y = Number(ys);
    const url = payload.slice(sep + 1);
    if (!Number.isFinite(x) || !Number.isFinite(y) || !url) return;
    const rect = todayWrapEl?.getBoundingClientRect();
    if (!rect || rect.width === 0 || rect.height === 0) return;
    if (x >= rect.left - 8 && x <= rect.right + 8 && y >= rect.top - 8 && y <= rect.bottom + 24) {
      const res = computeSidebarLinkDrop(y);
      void commands.runCommand(`tab.openBg=${res.beforeId ?? ""}|${url}`).catch(() => {});
    }
  });

  const todaySplitIndex = $derived(
    typeof newTabPos === "number" ? Math.min(Math.max(0, newTabPos), today.length) : 0,
  );
  const todayBefore = $derived(
    typeof newTabPos === "number" ? today.slice(0, todaySplitIndex) : [],
  );
  const todayAfter = $derived(
    typeof newTabPos === "number" ? today.slice(todaySplitIndex) : [],
  );

  // Private browsing keeps one space, so it has no switcher.
  const spaced = $derived(tabs.profile()?.kind !== "incognito" && tabs.activeSpace() !== undefined);
  const order = $derived(tabs.spaces().map((space) => space.id));
  let stage = $state<HTMLElement>();
  let sheet = $state<HTMLElement>();
  // The neighbours are drawn only while a swipe has them in view.
  let peeking = $state(false);
  const at = $derived(order.indexOf(tabs.activeSpaceId() ?? ""));
  const before = $derived(at > 0 ? tabs.spaces()[at - 1] : undefined);
  const after = $derived(at !== -1 ? tabs.spaces()[at + 1] : undefined);
  // What a space shows is kept, so that it can be drawn beside the next one.
  $effect(() => {
    const id = tabs.activeSpaceId();
    const nodes = tabs.sidebarNodes();
    const all = tabs.tabs();
    const active = tabs.activeId();
    const spaces = tabs.spaces();
    if (id) untrack(() => remember(id, { nodes, tabs: all, active }, spaces));
  });
  const canStep = (step: 1 | -1) => {
    const at = order.indexOf(tabs.activeSpaceId() ?? "");
    return spaced && at !== -1 && at + step >= 0 && at + step < order.length;
  };
  // Whatever moved the window to another space, the list arrives from the
  // side that space stands on.
  let shownSpace: string | null = null;
  $effect(() => {
    const next = tabs.activeSpaceId();
    untrack(() => {
      const from = shownSpace === null ? -1 : order.indexOf(shownSpace);
      const to = next === null ? -1 : order.indexOf(next);
      if (shownSpace !== null && next !== shownSpace && from !== -1 && to !== -1)
        arrive(stage, to > from ? 1 : -1);
      shownSpace = next;
    });
  });
</script>

<!--
  The only scrolling region in the chrome. Everything above it is pinned so a
  long tab list can never push a scrollbar up alongside the navigation row.

  Pinned tabs are separated by a rule rather than a heading: the rule says
  "these stay" without spending a row on a word, and the rows themselves carry
  the difference by having no close control.
-->
{#snippet newTabButton(withExtras: boolean)}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="new-tab-slot"
    class:is-dragging={draggingNewTab}
    data-cascade
    style:--cascade={0}
    onpointerdown={handleNewTabPointerDown}
  >
    <button
      type="button"
      class="new-tab"
      title="Yeni Sekme · Sürükleyerek konumunu değiştir"
      onclick={() => {
        if (swallowNewTabClick) return;
        tabs.open();
      }}
    >
      <Icon icon={Add01Icon} size={16} />
      <span>{m.new_tab()}</span>
    </button>
    {#if withExtras}{@render extras?.()}{/if}
  </div>
{/snippet}

<!-- Opening a tab never scrolls away with the tabs it adds to. -->
{#if spaced}
  <SpaceBar {extras} onOpenChange={(open) => (spacePanelOpen = open)} />
  {#if newTabPos === "top"}
    {@render newTabButton(false)}
  {/if}
{:else}
  {@render newTabButton(true)}
{/if}

<div
  bind:this={stage}
  class="space-stage"
  use:spaceSwipe={{ canStep, step: stepSpace, sheet: () => sheet, peek: (on) => (peeking = on) }}
>
  <div bind:this={sheet} class="space-sheet">
    {#if peeking && before}<SpacePeek space={before} side="prev" />{/if}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      bind:this={scrollerEl}
      data-sheet="current"
      data-tabs-drop
      data-under-panel
      use:rememberScroll={`${tabs.profile()?.id}/${tabs.activeSpaceId()}/tabs`}
      class="tab-scroller scroll-edges"
      data-glide-scroller
      {...backgroundClick}
      ondragover={(e) => {
        if (!draggingNewTab) return;
        e.preventDefault();
        dropTargetPos = computeNewTabDrop(e.clientY);
      }}
      ondrop={(e) => {
        if (!draggingNewTab) return;
        e.preventDefault();
        const pos = computeNewTabDrop(e.clientY);
        saveNewTabPos(pos);
        draggingNewTab = false;
        dropTargetPos = null;
      }}
    >
      {#if draggingNewTab && dropTargetPos === "top"}
        <div class="newtab-drop-line" aria-hidden="true"></div>
      {/if}

      <TabList
        {selection}
        {rangeOrder}
        onVisibleOrder={(order) => (pinnedOrder = order)}
        selectionEscapeBlocked={spacePanelOpen}
        entries={pinned}
        section="pinned"
        label={m.pinned_tabs()}
        cascadeFrom={1}
        {splitting}
        {onSelect}
      />

      {#if pinned.length > 0}
        <div class="tab-divider" aria-hidden="true"></div>
      {/if}

      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        bind:this={todayWrapEl}
        class="today-list-wrap"
        ondragover={onTodayDragOver}
        ondragleave={onTodayDragLeave}
        ondrop={onTodayDrop}
      >
        {#if linkDropIndicatorY !== null}
          <div class="sidebar-link-drop-line" style:top="{linkDropIndicatorY}px" aria-hidden="true"></div>
        {/if}
        {#if spaced && typeof newTabPos === "number"}
          {#if todayBefore.length > 0}
            <TabList
              {selection}
              {rangeOrder}
              onVisibleOrder={(order) => (todayOrder = order)}
              selectionEscapeBlocked={spacePanelOpen}
              entries={todayBefore}
              section="today"
              label={m.open_tabs()}
              cascadeFrom={pinned.length + 1}
              {splitting}
              {onSelect}
            />
          {/if}
          {@render newTabButton(false)}
          {#if todayAfter.length > 0}
            <TabList
              {selection}
              {rangeOrder}
              onVisibleOrder={() => {}}
              selectionEscapeBlocked={spacePanelOpen}
              entries={todayAfter}
              section="today"
              label={m.open_tabs()}
              cascadeFrom={pinned.length + todayBefore.length + 1}
              {splitting}
              {onSelect}
            />
          {/if}
        {:else}
          <TabList
            {selection}
            {rangeOrder}
            onVisibleOrder={(order) => (todayOrder = order)}
            selectionEscapeBlocked={spacePanelOpen}
            entries={today}
            section="today"
            label={m.open_tabs()}
            cascadeFrom={pinned.length + 1}
            {splitting}
            {onSelect}
          />
        {/if}
      </div>

      {#if spaced && newTabPos === "bottom"}
        {@render newTabButton(false)}
      {/if}

      {#if draggingNewTab && dropTargetPos === "bottom"}
        <div class="newtab-drop-line" aria-hidden="true"></div>
      {/if}
    </div>
    <TabSelectionBar {selection} />
    {#if peeking && after}<SpacePeek space={after} side="next" />{/if}
  </div>
</div>

<style>
  /* The spaces side by side as one sheet; only the middle one is the list. */
  .space-stage {
    position: relative;
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    overflow: clip;
  }

  .space-sheet {
    position: relative;
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
  }

  .tab-scroller {
    min-height: 0;
    flex: 1;
    overflow-y: auto;
    overscroll-behavior: contain;
    padding-block-end: 4px;
  }

  .tab-divider {
    height: 1px;
    margin: 5px calc(var(--sidebar-inset) + 8px);
    background: var(--color-border);
  }

  .new-tab-slot {
    display: flex;
    flex: none;
    align-items: center;
    gap: 2px;
    padding-inline: var(--sidebar-inset);
    padding-block: 2px calc(var(--sidebar-row-gap) + 2px);
  }

  .new-tab {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: var(--row-sidebar);
    padding-inline: 8px;
    border: 0;
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: var(--sidebar-row-text);
    font-weight: var(--sidebar-row-weight);
    letter-spacing: -0.005em;
    text-align: start;
    cursor: default;
    outline: none;
    transition:
      background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);
  }

  .new-tab:hover {
    background: var(--row-hover);
    color: var(--color-label-secondary);
  }

  .new-tab-slot.is-dragging {
    opacity: 0.45;
  }

  .newtab-drop-line {
    height: 2px;
    margin: 2px calc(var(--sidebar-inset) + 6px);
    border-radius: 2px;
    background: #38bdf8;
  }

  .today-list-wrap {
    position: relative;
  }

  .sidebar-link-drop-line {
    position: absolute;
    left: 6px;
    right: 6px;
    height: 2px;
    border-radius: 2px;
    background: #38bdf8;
    pointer-events: none;
    z-index: 20;
  }
</style>
