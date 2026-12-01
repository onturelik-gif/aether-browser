<script lang="ts">
  import { onMount } from "svelte";
  import type { DividerView } from "$shared/ipc/bindings";
  import { commands } from "$shared/ipc/bindings";
  import { layout } from "$domain/layout";

  const KEYBOARD_STEP = 12;
  const KEYBOARD_LARGE_STEP = 36;

  type EdgeSide = "left" | "right" | "top" | "bottom";

  let animationFrame = 0;
  let activePointer: number | null = null;
  let captureTarget: HTMLElement | null = null;
  let previousCursor = "";
  let keyboardBusy = false;
  let edgeSide = $state<EdgeSide | null>(null);
  let hoveredIndex = $state<number | null>(null);
  let popoverActive = false;

  function setDividerPopover(rect: { x: number; y: number; w: number; h: number } | null) {
    if (rect) {
      popoverActive = true;
      void commands
        .runCommand(
          `topbar.popover=${Math.round(rect.x)},${Math.round(rect.y)},${Math.round(rect.w)},${Math.round(rect.h)}`,
        )
        .catch(() => {});
    } else if (popoverActive) {
      popoverActive = false;
      void commands.runCommand("topbar.popover=off").catch(() => {});
    }
  }

  function detectEdgeSide(x: number, y: number, vertical: boolean): EdgeSide | null {
    if (vertical) {
      const margin = Math.max(96, window.innerWidth * 0.09);
      if (x <= margin) return "left";
      if (x >= window.innerWidth - margin) return "right";
      return null;
    }
    const margin = Math.max(84, window.innerHeight * 0.1);
    if (y <= margin) return "top";
    if (y >= window.innerHeight - margin) return "bottom";
    return null;
  }

  function edgeLabel(side: EdgeSide | null): string {
    switch (side) {
      case "left":
        return "◀ Solu Kapat";
      case "right":
        return "Sağı Kapat ▶";
      case "top":
        return "▲ Üstü Kapat";
      case "bottom":
        return "Altı Kapat ▼";
      default:
        return "Split Kapat";
    }
  }

  function handleUnsplit(event: MouseEvent, side: EdgeSide | null = null) {
    event.stopPropagation();
    event.preventDefault();
    edgeSide = null;
    hoveredIndex = null;
    setDividerPopover(null);
    if (side) {
      void commands.runCommand(`split.closeSide=${side}`).catch(() => {});
    } else {
      void commands.tabsUnsplit();
    }
  }

  const coordinate = (value: number | null): number => value ?? 0;

  function center(divider: DividerView): { x: number; y: number } {
    return {
      x: coordinate(divider.x) + coordinate(divider.width) / 2,
      y: coordinate(divider.y) + coordinate(divider.height) / 2,
    };
  }

  function relativePosition(divider: DividerView): number {
    const point = center(divider);
    const total = divider.vertical ? window.innerWidth : window.innerHeight;
    const position = divider.vertical ? point.x : point.y;
    if (total <= 0) return 50;
    return Math.round(Math.min(100, Math.max(0, (position / total) * 100)));
  }

  function restorePointerState(): void {
    const target = captureTarget;
    const pointer = activePointer;
    activePointer = null;
    captureTarget = null;
    // Releasing capture can deliver lostpointercapture synchronously.
    if (target && pointer != null && target.hasPointerCapture(pointer)) {
      target.releasePointerCapture(pointer);
    }
    document.body.style.cursor = previousCursor;
  }

  let activeVertical = true;

  function handleMove(event: PointerEvent): void {
    if (event.pointerId !== activePointer || animationFrame !== 0) return;

    const { clientX: x, clientY: y } = event;
    const nextEdge = detectEdgeSide(x, y, activeVertical);
    edgeSide = nextEdge;
    if (nextEdge) {
      const w = 156;
      const h = 40;
      setDividerPopover({
        x: Math.max(8, Math.min(window.innerWidth - w - 8, x - w / 2)),
        y: Math.max(8, Math.min(window.innerHeight - h - 8, y - h / 2)),
        w,
        h,
      });
    } else if (popoverActive) {
      setDividerPopover(null);
    }
    animationFrame = requestAnimationFrame(() => {
      animationFrame = 0;
      layout.drag(x, y);
    });
  }

  function finishPointer(x: number | null, y: number | null): void {
    if (activePointer == null) return;
    if (animationFrame !== 0) {
      cancelAnimationFrame(animationFrame);
      animationFrame = 0;
    }

    const closingSide =
      x !== null && y !== null ? detectEdgeSide(x, y, activeVertical) : edgeSide;
    layout.release(x, y);
    restorePointerState();
    edgeSide = null;
    if (closingSide) {
      setDividerPopover(null);
      void commands.runCommand(`split.closeSide=${closingSide}`).catch(() => {});
    }
  }

  function handleUp(event: PointerEvent): void {
    if (event.pointerId !== activePointer) return;

    // The final coordinate and release remain one ordered native command.
    // Separate fire-and-forget drag/release calls could persist the previous
    // animation frame's ratio.
    finishPointer(
      event.type === "pointerup" ? event.clientX : null,
      event.type === "pointerup" ? event.clientY : null,
    );
  }

  const handleBlur = () => finishPointer(null, null);

  function handleDown(event: PointerEvent, vertical: boolean): void {
    if (activePointer != null || event.button !== 0) return;

    event.preventDefault();
    activePointer = event.pointerId;
    activeVertical = vertical;
    captureTarget = event.currentTarget as HTMLElement;
    previousCursor = document.body.style.cursor;
    captureTarget.setPointerCapture(event.pointerId);
    layout.grab(event.clientX, event.clientY);
    document.body.style.cursor = vertical ? "col-resize" : "row-resize";
  }

  async function handleKeydown(event: KeyboardEvent, divider: DividerView): Promise<void> {
    let direction = 0;
    if (divider.vertical && event.key === "ArrowLeft") direction = -1;
    if (divider.vertical && event.key === "ArrowRight") direction = 1;
    if (!divider.vertical && event.key === "ArrowUp") direction = -1;
    if (!divider.vertical && event.key === "ArrowDown") direction = 1;
    if (direction === 0 || keyboardBusy) return;

    event.preventDefault();
    const step = event.shiftKey ? KEYBOARD_LARGE_STEP : KEYBOARD_STEP;
    const point = center(divider);
    keyboardBusy = true;

    try {
      // Awaiting admission preserves command order for keyboard interaction;
      // the native protocol and its authoritative captured divider stay the
      // same as for pointer dragging.
      await commands.dividerGrab(point.x, point.y);
      await commands.dividerRelease(
        divider.vertical ? point.x + direction * step : point.x,
        divider.vertical ? point.y : point.y + direction * step,
      );
    } catch {
      // Native owns admission and diagnostics. A disappearing split or window
      // during the gesture is a benign no-op for this transient control.
    } finally {
      keyboardBusy = false;
    }
  }

  onMount(() => {
    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", handleUp);
    window.addEventListener("pointercancel", handleUp);
    window.addEventListener("lostpointercapture", handleUp);
    window.addEventListener("blur", handleBlur);

    return () => {
      window.removeEventListener("pointermove", handleMove);
      window.removeEventListener("pointerup", handleUp);
      window.removeEventListener("pointercancel", handleUp);
      window.removeEventListener("lostpointercapture", handleUp);
      window.removeEventListener("blur", handleBlur);

      finishPointer(null, null);
    };
  });
</script>

<!-- The index is the only stable identity in the native projection. Keeping it
     as the key preserves each hit target while coordinates change, so browser
     pointer capture survives a drag frame. -->
{#each layout.dividers() as divider, index (index)}
  {@const pt = center(divider)}
  {@const currentEdge = edgeSide ?? detectEdgeSide(pt.x, pt.y, divider.vertical)}
  {@const atEdge = currentEdge !== null}
  {@const showClose = hoveredIndex === index || atEdge}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="group fixed z-40 touch-none"
    style:left={`${coordinate(divider.x)}px`}
    style:top={`${coordinate(divider.y)}px`}
    style:width={`${coordinate(divider.width)}px`}
    style:height={`${coordinate(divider.height)}px`}
    style:cursor={divider.vertical ? "col-resize" : "row-resize"}
    onpointerenter={() => {
      hoveredIndex = index;
      const w = atEdge ? 148 : 34;
      const h = 34;
      setDividerPopover({
        x: Math.max(8, Math.min(window.innerWidth - w - 8, pt.x - w / 2)),
        y: Math.max(8, Math.min(window.innerHeight - h - 8, pt.y - h / 2)),
        w,
        h,
      });
    }}
    onpointerleave={() => {
      if (hoveredIndex === index) hoveredIndex = null;
      if (!atEdge) setDividerPopover(null);
    }}
  >
    <input
      type="range"
      aria-label="Split position"
      aria-orientation={divider.vertical ? "vertical" : "horizontal"}
      min="0"
      max="100"
      value={relativePosition(divider)}
      class="peer absolute inset-0 m-0 h-full w-full touch-none appearance-none bg-transparent opacity-0 outline-none"
      style:cursor={divider.vertical ? "col-resize" : "row-resize"}
      onpointerdown={(event) => handleDown(event, divider.vertical)}
      onkeydown={(event) => void handleKeydown(event, divider)}
      oninput={(event) => (event.currentTarget.value = `${relativePosition(divider)}`)}
    />
    <span
      aria-hidden="true"
      class={`pointer-events-none absolute bg-border opacity-0 transition-opacity group-hover:opacity-80 peer-focus-visible:opacity-100 ${
        divider.vertical
          ? "top-0 bottom-0 left-1/2 w-px -translate-x-1/2"
          : "top-1/2 right-0 left-0 h-px -translate-y-1/2"
      }`}
    ></span>
    {#if showClose}
      <button
        type="button"
        class="split-unsplit-btn"
        class:expanded={atEdge}
        title="Sola/sağa sürükleyerek paneli kapat veya tıkla"
        onpointerdown={(e) => e.stopPropagation()}
        onclick={(e) => handleUnsplit(e, currentEdge)}
      >
        {#if atEdge}
          <span>{edgeLabel(currentEdge)}</span>
        {:else}
          <span aria-hidden="true">×</span>
        {/if}
      </button>
    {/if}
  </div>
{/each}

<style>
  .split-unsplit-btn {
    position: absolute;
    left: 50%;
    top: 50%;
    transform: translate(-50%, -50%);
    z-index: 50;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 26px;
    min-width: 26px;
    padding: 0 7px;
    border-radius: 999px;
    border: 1px solid rgba(255, 255, 255, 0.22);
    background: rgba(20, 22, 28, 0.92);
    color: #f1f5f9;
    font-size: 13px;
    font-weight: 600;
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
    box-shadow: 0 4px 14px rgba(0, 0, 0, 0.45);
    transition: background-color 120ms ease, transform 120ms ease;
  }

  .split-unsplit-btn.expanded {
    padding: 0 11px;
    font-size: 11.5px;
    border-color: rgba(248, 113, 113, 0.45);
    background: rgba(30, 20, 24, 0.96);
    color: #fecaca;
  }

  .split-unsplit-btn:hover {
    background: rgba(239, 68, 68, 0.9);
    color: #ffffff;
  }
</style>
