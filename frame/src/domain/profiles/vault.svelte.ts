import { preferences } from "$domain/preferences";
import * as profiles from "./profiles.svelte";

const VAULT_NAME = "Özel Alan";

export function vaultProfile() {
  const id = preferences.value("vault.profile-id");
  const all = profiles.all();
  if (id) {
    const found = all.find((p) => p.id === id);
    if (found) return found;
  }
  return all.find((p) => p.name === VAULT_NAME) ?? null;
}

export function inVault(): boolean {
  const vault = vaultProfile();
  return vault !== null && profiles.current()?.id === vault.id;
}

export function hasLock(): boolean {
  return preferences.value("vault.pin-hash").length === 64;
}

export async function hashPin(pin: string): Promise<string> {
  const bytes = new TextEncoder().encode(`aether-vault:${pin}`);
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export async function verifyPin(pin: string): Promise<boolean> {
  const saved = preferences.value("vault.pin-hash");
  if (!saved) return true;
  return (await hashPin(pin)) === saved;
}

export async function setPin(pin: string | null): Promise<void> {
  const trimmed = pin?.trim() ?? "";
  if (!trimmed) {
    await preferences.set("vault.pin-hash", "");
    return;
  }
  const hashed = await hashPin(trimmed);
  await preferences.set("vault.pin-hash", hashed);
}

export async function openVault(pin?: string): Promise<"ok" | "wrong_pin" | "error"> {
  if (hasLock()) {
    if (!pin || !(await verifyPin(pin))) {
      return "wrong_pin";
    }
  }
  const current = profiles.current();
  let vault = vaultProfile();
  if (current && (!vault || current.id !== vault.id)) {
    void preferences.set("vault.return-profile-id", current.id);
  }
  if (!vault) {
    const ok = await profiles.create(
      VAULT_NAME,
      { style: "symbol", color: 4, symbol: 2, photo: null },
      true,
    );
    if (!ok) {
      return "error";
    }
    for (let i = 0; i < 20; i++) {
      vault = profiles.all().find((p) => p.name === VAULT_NAME) ?? null;
      if (vault) break;
      await new Promise((r) => setTimeout(r, 50));
    }
    if (vault) {
      await preferences.set("vault.profile-id", vault.id);
    }
    return "ok";
  }
  if (preferences.value("vault.profile-id") !== vault.id) {
    void preferences.set("vault.profile-id", vault.id);
  }
  await profiles.switchTo(vault.id);
  return "ok";
}

export async function leaveVault(): Promise<void> {
  const vault = vaultProfile();
  const returnId = preferences.value("vault.return-profile-id");
  const all = profiles.all();
  const target =
    (returnId && returnId !== vault?.id ? all.find((p) => p.id === returnId) : null) ??
    all.find((p) => p.id !== vault?.id);
  if (target) {
    await profiles.switchTo(target.id);
  }
}
