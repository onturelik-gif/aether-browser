<script lang="ts">
  import type { Snippet } from "svelte";
  import { Download04Icon, PuzzleIcon } from "@hugeicons/core-free-icons";
  import { tabs } from "$domain/tabs";
  import { surface } from "$domain/surface";
  import Disclosure from "$shared/ui/Disclosure";
  import Icon from "$shared/ui/Icon";
  import DownloadsPopover from "$features/downloads/components/DownloadsPopover.svelte";
  import { ExtensionsSection } from "$features/extensions";
  import ToolShelf from "./ToolShelf.svelte";

  let {
    sites,
    above,
    compact = false,
    roomy = false,
    tools = true,
    foot,
  }: {
    sites?: Snippet;
    /** Kept sites that did not fit beside the shelf, in rows over it. */
    above?: Snippet;
    compact?: boolean;
    /** At rail width with a tool beside it, the profile's stack has room. */
    roomy?: boolean;
    /** The profile and its tools; Work keeps its own on the canvas. */
    tools?: boolean;
    /** An optional final control at the foot of the column. */
    foot?: Snippet;
  } = $props();

  let dlOpen = $state(false);
  let dlActive = $state(false);
  let dlUnseenCompleted = $state(false);
</script>

<!--
  The base of the column. Its bottom row is the mini-apps and as many kept
  sites as fit beside them; the rest of the sites stack in full-width rows
  above, growing upwards, so the shelf never moves and the column above only
  gives up a row when a whole row has been filled.
-->
<!-- The base of the column settles last, once the list above it has. -->
<footer
  class="dock"
  data-compact={compact}
  data-foot={foot ? "" : undefined}
  data-cascade
  style:--cascade={8}
>
  {#if above}<div class="dock-above" data-under-panel>{@render above()}</div>{/if}
  <!-- In the row the profile leads, followed by Extensions & Downloads in an even 3-column grid. -->
  {#if !compact && tools}
    <div class="dock-base dock-base-grid">
      <div class="dock-grid-tile dock-profile-col"><ToolShelf /></div>
      <div class="dock-grid-tile">
        <Disclosure
          label="Eklentiler"
          triggerTitle="Eklentiler"
          triggerClass="dock-util-btn"
          panelClass="dock-up-panel utilities-panel sidebar-softens"
          align="start"
        >
          {#snippet trigger()}
            <Icon icon={PuzzleIcon} size={17} strokeWidth={1.75} />
          {/snippet}
          <div class="dock-ext-wrap">
            <ExtensionsSection />
          </div>
        </Disclosure>
      </div>
      <div class="dock-grid-tile">
        <Disclosure
          label="İndirilenler"
          triggerTitle="İndirilenler"
          triggerClass="dock-util-btn"
          panelClass="dock-up-panel dock-dl-panel sidebar-softens"
          align="end"
          onopen={() => {
            dlOpen = true;
            dlUnseenCompleted = false;
          }}
          onclose={() => {
            dlOpen = false;
          }}
        >
          {#snippet trigger()}
            <span class="dock-dl-trigger">
              <Icon icon={Download04Icon} size={17} strokeWidth={1.75} />
              {#if dlActive}
                <span class="dock-dl-dot dock-dl-dot-active" aria-hidden="true"></span>
              {:else if dlUnseenCompleted}
                <span class="dock-dl-dot dock-dl-dot-done" aria-hidden="true"></span>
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
      </div>
    </div>
    {@render foot?.()}
  {:else}
    <div class="dock-base">
      {#if sites}<div class="dock-sites-slot">
          {@render sites()}
        </div>{/if}
      {#if tools && compact}<span class="dock-rule" aria-hidden="true"></span><ToolShelf
          compact
          {roomy}
        />{/if}
      {#if foot}<span class="dock-rule" aria-hidden="true"></span>{@render foot()}{/if}
    </div>
  {/if}
</footer>

<style>
  .dock {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: var(--dock-gap);
    margin-block-start: 8px;
    padding: 0 var(--sidebar-inset) var(--sidebar-inset);
  }

  .dock-above {
    display: flex;
    flex-direction: column;
    gap: var(--dock-gap);
  }

  .dock-above:not(:has(> :not([hidden]))) {
    display: none;
  }

  .dock-base {
    display: flex;
    align-items: center;
    gap: var(--dock-shelf-gap);
  }

  .dock-base-grid {
    position: relative;
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--dock-gap, 6px);
    width: 100%;
  }

  .dock-grid-tile {
    min-width: 0;
    height: 40px;
  }

  .dock-grid-tile :global(.shelf),
  .dock-grid-tile :global(.ui-disclosure) {
    width: 100%;
    height: 100%;
  }

  .dock-grid-tile:not(.dock-profile-col) :global(.ui-disclosure) {
    position: static;
  }

  .dock[data-compact="false"] .dock-base-grid .dock-grid-tile.dock-profile-col :global(.shelf .case),
  .dock-grid-tile :global(.case),
  .dock-grid-tile :global(.dock-util-btn) {
    position: relative;
    display: grid;
    place-items: center;
    width: 100%;
    height: 40px !important;
    margin-inline: 0;
    padding: 0;
    border: 0;
    border-radius: 11px !important;
    background: var(--color-tile) !important;
    box-shadow: var(--shine), var(--shadow-tile) !important;
    color: var(--color-label-secondary);
    cursor: default;
    transition:
      background-color var(--motion-fast) var(--ease-out),
      box-shadow var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out),
      scale var(--motion-slow) var(--ease-spring);
  }

  .dock[data-compact="false"] .dock-base-grid .dock-grid-tile.dock-profile-col :global(.shelf .case:hover),
  .dock[data-compact="false"] .dock-base-grid .dock-grid-tile.dock-profile-col :global(.shelf .case[data-state="open"]),
  .dock[data-compact="false"] .dock-base-grid .dock-grid-tile.dock-profile-col :global(.shelf .case.case-lit),
  .dock-grid-tile :global(.dock-util-btn:hover),
  .dock-grid-tile :global(.dock-util-btn[data-state="open"]) {
    background: var(--color-tile-hover) !important;
    color: var(--color-text);
  }

  .dock-grid-tile :global(.dock-util-btn:active) {
    scale: 0.95;
  }

  .dock-grid-tile :global(.dock-up-panel) {
    left: 0 !important;
    right: 0 !important;
    inset-inline: 0 !important;
    width: 100% !important;
    min-width: 0 !important;
    max-width: 100% !important;
    box-sizing: border-box;
    top: auto !important;
    bottom: calc(100% + 8px) !important;
    transform-origin: bottom center;
  }

  .dock-ext-wrap {
    width: 100%;
    min-width: 0;
    padding: 2px 0;
  }

  .dock-dl-trigger {
    position: relative;
    display: inline-grid;
    place-items: center;
  }

  .dock-dl-dot {
    position: absolute;
    top: -3px;
    right: -3px;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #38bdf8;
    box-shadow: 0 0 0 1.5px var(--color-tile, #23262e);
    pointer-events: none;
  }

  .dock-dl-dot-active {
    animation: dock-dl-pulse 1.3s ease-in-out infinite;
  }

  .dock-dl-dot-done {
    background: #38bdf8;
    box-shadow:
      0 0 0 1.5px var(--color-tile, #23262e),
      0 0 6px rgba(56, 189, 248, 0.75);
  }

  @keyframes dock-dl-pulse {
    0%,
    100% {
      transform: scale(1);
      box-shadow:
        0 0 0 1.5px var(--color-tile, #23262e),
        0 0 0 0 rgba(56, 189, 248, 0.65);
    }
    50% {
      transform: scale(1.12);
      box-shadow:
        0 0 0 1.5px var(--color-tile, #23262e),
        0 0 0 4px rgba(56, 189, 248, 0);
    }
  }

  /* Ours on one side of the rule, the web's on the other. */
  .dock-rule {
    flex: none;
    align-self: center;
    width: 1px;
    height: calc(var(--dock-tile) - 14px);
    border-radius: var(--radius-capsule);
    background: var(--color-border);
  }

  .dock-sites-slot {
    flex: 1;
    min-width: 0;
  }

  /* The rail stacks the same three parts it does at full width. */
  .dock[data-compact="true"] {
    align-items: center;
    gap: 8px;
    padding-block-end: 8px;
  }

  /* Work's window has no bottom gutter of its own, so its foot brings Browse's: the profile stands where it does there. */
  .dock[data-compact="true"][data-foot] {
    padding-block-end: 16px;
  }

  .dock[data-compact="true"] .dock-base {
    flex-direction: column;
    gap: 8px;
  }

  .dock[data-compact="true"] .dock-rule {
    width: 22px;
    height: 1px;
  }

  /* The kept sites are a step of the rail themselves, so with none the rule
     stands one gap below what is above the dock, as the profile stands one
     below the rule. */
  .dock[data-compact="true"] .dock-sites-slot {
    display: contents;
  }
</style>
