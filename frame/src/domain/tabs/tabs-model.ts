import type { ItemsState, TabView } from "$shared/ipc/bindings";

export const ZERO_PROJECTION_REVISION = "00000000000000000000000000000000";

export type PresentationTab = {
  tab: TabView;
  active: string | null;
};

export function initialItemsState(): ItemsState {
  return {
    projection_revision: ZERO_PROJECTION_REVISION,
    profile: null,
    spaces: [],
    active_space_id: null,
    nodes: [],
    tabs: [],
    active: null,
    split_group: null,
  };
}

function sameNodes(a: ItemsState["nodes"], b: ItemsState["nodes"]) {
  return (
    a.length === b.length &&
    a.every((node, index) => {
      const other = b[index]!;
      if (
        node.id !== other.id ||
        node.parent_id !== other.parent_id ||
        node.section !== other.section
      )
        return false;
      const left = node.kind;
      const right = other.kind;
      if (left.type === "tab") return right.type === "tab" && left.tab_id === right.tab_id;
      return (
        right.type === "folder" &&
        left.name === right.name &&
        left.color === right.color &&
        left.collapsed === right.collapsed
      );
    })
  );
}

/**
 * Framework-free projection admission for privileged browser chrome.
 *
 * Rust emits fixed-width lowercase hexadecimal revisions from one monotonic
 * process-local sequence. Lexicographic ordering is therefore exact. Keep
 * this admission layer independent of Svelte so rendering migrations cannot
 * weaken stale-projection rejection.
 */
export class TabProjectionModel {
  #state: ItemsState;
  #appliedGlobalRevision: string;
  readonly #appliedTabRevisions = new Map<string, string>();

  constructor(initial: ItemsState = initialItemsState()) {
    this.#state = initial;
    this.#appliedGlobalRevision = initial.projection_revision;
    for (const tab of initial.tabs) {
      this.#appliedTabRevisions.set(tab.id, tab.projection_revision);
    }
  }

  get value(): ItemsState {
    return this.#state;
  }

  applySnapshot(candidate: ItemsState): boolean {
    if (candidate.projection_revision <= this.#appliedGlobalRevision) return false;

    this.#appliedGlobalRevision = candidate.projection_revision;
    for (const tab of candidate.tabs) {
      const previous = this.#appliedTabRevisions.get(tab.id);
      if (previous === undefined || tab.projection_revision > previous) {
        this.#appliedTabRevisions.set(tab.id, tab.projection_revision);
      }
    }
    // Native keeps an unchanged tab's revision; keeping its object too means
    // a tab switch re-renders only the rows that changed.
    const previous = this.#state;
    let tabs = previous.tabs;
    if (
      tabs.length !== candidate.tabs.length ||
      candidate.tabs.some(
        (tab, index) =>
          tab.id !== tabs[index]!.id ||
          tab.projection_revision !== tabs[index]!.projection_revision,
      )
    ) {
      const kept = new Map(previous.tabs.map((tab) => [tab.id, tab]));
      tabs = candidate.tabs.map((tab) => {
        const old = kept.get(tab.id);
        return old?.projection_revision === tab.projection_revision ? old : tab;
      });
    }
    const nodes = sameNodes(previous.nodes, candidate.nodes) ? previous.nodes : candidate.nodes;
    this.#state = { ...candidate, tabs, nodes };
    return true;
  }

  applyTab(tab: TabView): boolean {
    if (!this.#admitTabRevision(tab)) return false;

    const index = this.#state.tabs.findIndex((candidate) => candidate.id === tab.id);
    if (index !== -1) {
      const tabs = this.#state.tabs.slice();
      tabs[index] = tab;
      this.#state = { ...this.#state, tabs };
    }
    return true;
  }

  applyPresentation({ tab, active }: PresentationTab): boolean {
    // A presentation carries the active tab as it was when it was sent. One
    // that arrives after a newer snapshot (a page restored on the way out of
    // Settings, then a new tab opened) still brings its tab up to date, but
    // the snapshot's choice of tab stands.
    const current = tab.projection_revision > this.#appliedGlobalRevision;
    if (!this.#admitTabRevision(tab)) return false;

    const index = this.#state.tabs.findIndex((candidate) => candidate.id === tab.id);
    const tabs = this.#state.tabs.slice();
    if (index !== -1) tabs[index] = tab;
    this.#state = { ...this.#state, tabs, active: current ? active : this.#state.active };
    return true;
  }

  #admitTabRevision(tab: TabView): boolean {
    const previous = this.#appliedTabRevisions.get(tab.id) ?? ZERO_PROJECTION_REVISION;
    if (tab.projection_revision <= previous) return false;

    this.#appliedTabRevisions.set(tab.id, tab.projection_revision);
    if (tab.projection_revision > this.#appliedGlobalRevision) {
      this.#appliedGlobalRevision = tab.projection_revision;
    }
    return true;
  }
}
