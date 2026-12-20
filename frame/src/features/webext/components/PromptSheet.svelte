<script lang="ts">
  import type { Snippet } from "svelte";
  import { untrack } from "svelte";
  import { holdChromeModal } from "$domain/surface";
  import { preferences } from "$domain/preferences";
  import {
    COMPACT_WIDTH,
    effectiveWidth,
    expandBriefly,
    hasPanel,
  } from "$session/sidebar-mode.svelte";

  let {
    labelledby,
    describedby,
    children,
  }: { labelledby: string; describedby: string; children: Snippet } = $props();

  const INSET = 8;

  // In top mode there is no sidebar beside the native page. Keep the page
  // off the stage for the lifetime of this prompt, including access requests.
  const top = $derived(preferences.value("sidebar.mode") === "top");
  const beside = $derived(!top && hasPanel());
  const left = $derived(beside ? COMPACT_WIDTH + INSET : INSET);
  $effect(() => {
    if (top) return holdChromeModal();
    if (!beside) return untrack(() => expandBriefly());
  });
</script>

<div
  role="alertdialog"
  aria-modal="true"
  aria-labelledby={labelledby}
  aria-describedby={describedby}
  class="sheet prompt-sheet"
  class:centered={top}
  style:left={top ? undefined : `${left}px`}
  style:width={top ? undefined : `${Math.max(effectiveWidth() - left - INSET, 220)}px`}
>
  {@render children()}
</div>

<style>
  /* As under the column's own menus, what the prompt lies over steps back
     and holds still; a veil would stop at the column's edge, short of the
     page and the window's frame. */
  :global(body:has(.prompt-sheet) .sidebar-browser-column > *) {
    opacity: 0.18;
    pointer-events: none;
    transition: opacity var(--motion-base) var(--ease-out);
  }

  .sheet {
    position: fixed;
    top: 50%;
    translate: 0 -50%;
    z-index: 51;
    box-sizing: border-box;
    max-height: calc(100vh - 56px);
    overflow-y: auto;
    padding: 16px;
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-panel);
    background: var(--color-raised);
    box-shadow: var(--shadow-overlay);
    text-align: start;
    animation: sheet-in var(--motion-slow) var(--ease-out) both;
  }

  .sheet.centered {
    left: 50%;
    width: min(400px, calc(100vw - 32px));
    translate: -50% -50%;
    overflow-wrap: anywhere;
    -webkit-app-region: no-drag;
  }

  @keyframes sheet-in {
    from {
      opacity: 0;
      scale: 0.97;
    }
  }
</style>
