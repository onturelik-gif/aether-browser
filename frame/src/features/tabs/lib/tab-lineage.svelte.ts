import { SvelteMap } from "svelte/reactivity";
import { preferences } from "$domain/preferences";

const MAX_LINEAGE_ENTRIES = 400;

/** Tracks direct opener lineage (`childId -> parentId`) so nested groups form a true tree. */
const parentByChild = new SvelteMap<string, string>();
let lastHydratedRaw = "";
let persistTimer: ReturnType<typeof setTimeout> | null = null;

function schedulePersistLineage() {
  if (persistTimer !== null) clearTimeout(persistTimer);
  persistTimer = setTimeout(() => {
    persistTimer = null;
    const entries = Array.from(parentByChild.entries()).slice(-MAX_LINEAGE_ENTRIES);
    const serialized = entries.length > 0 ? JSON.stringify(Object.fromEntries(entries)) : "";
    lastHydratedRaw = serialized;
    void preferences.set("tabs.lineage", serialized);
  }, 150);
}

export function hydrateTabLineage(raw: string) {
  if (!raw || raw === lastHydratedRaw) return;
  lastHydratedRaw = raw;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
    for (const [childId, parentId] of Object.entries(parsed as Record<string, unknown>)) {
      if (
        typeof childId === "string" &&
        typeof parentId === "string" &&
        childId &&
        parentId &&
        childId !== parentId &&
        !parentByChild.has(childId)
      ) {
        parentByChild.set(childId, parentId);
      }
    }
  } catch {
    // Ignore malformed persisted lineage.
  }
}

export function recordTabLineage(parentId: string, childId: string) {
  if (!parentId || !childId || parentId === childId) return;
  // Guard against cycles while preserving direct parent-child depth.
  let cursor: string | undefined = parentId;
  const seen = new Set<string>([childId]);
  while (cursor) {
    if (seen.has(cursor)) return;
    seen.add(cursor);
    cursor = parentByChild.get(cursor);
  }
  if (parentByChild.get(childId) === parentId) return;
  parentByChild.set(childId, parentId);
  schedulePersistLineage();
}

/** A native ungroup must survive the next projection and session restore. */
export function forgetTabParent(childId: string) {
  if (parentByChild.delete(childId)) schedulePersistLineage();
}

export function getTabParent(childId: string): string | undefined {
  return parentByChild.get(childId);
}
