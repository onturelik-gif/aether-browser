<script lang="ts">
  import { vault } from "$domain/profiles";
  import { LockIcon, Shield01Icon } from "@hugeicons/core-free-icons";
  import Icon from "$shared/ui/Icon";

  let { ondone }: { ondone?: () => void } = $props();

  let active = $derived(vault.inVault());
  let locked = $derived(vault.hasLock());

  let mode = $state<"idle" | "unlock" | "set-pin" | "remove-pin">("idle");
  let pinInput = $state("");
  let currentPinInput = $state("");
  let error = $state("");
  let busy = $state(false);

  async function handleMainClick() {
    error = "";
    if (active) {
      ondone?.();
      return;
    }
    if (locked) {
      mode = "unlock";
      pinInput = "";
      return;
    }
    busy = true;
    const res = await vault.openVault();
    busy = false;
    if (res === "ok") ondone?.();
    else error = "Özel alan açılamadı.";
  }

  async function submitUnlock(e: SubmitEvent) {
    e.preventDefault();
    if (!pinInput.trim() || busy) return;
    error = "";
    busy = true;
    const res = await vault.openVault(pinInput.trim());
    busy = false;
    if (res === "ok") {
      mode = "idle";
      pinInput = "";
      ondone?.();
    } else if (res === "wrong_pin") {
      error = "Şifre hatalı.";
    } else {
      error = "Özel alan açılamadı.";
    }
  }

  async function submitSetPin(e: SubmitEvent) {
    e.preventDefault();
    if (busy) return;
    error = "";
    if (locked) {
      const ok = await vault.verifyPin(currentPinInput.trim());
      if (!ok) {
        error = "Mevcut şifre hatalı.";
        return;
      }
    }
    if (!pinInput.trim()) {
      error = "Yeni şifre boş olamaz.";
      return;
    }
    busy = true;
    await vault.setPin(pinInput.trim());
    busy = false;
    mode = "idle";
    pinInput = "";
    currentPinInput = "";
  }

  async function submitRemovePin(e: SubmitEvent) {
    e.preventDefault();
    if (busy) return;
    error = "";
    const ok = await vault.verifyPin(currentPinInput.trim());
    if (!ok) {
      error = "Mevcut şifre hatalı.";
      return;
    }
    busy = true;
    await vault.setPin(null);
    busy = false;
    mode = "idle";
    currentPinInput = "";
  }
</script>

<div class="vault-section">
  <div class="vault-divider" aria-hidden="true"></div>
  <div class="vault-row" data-active={active || undefined}>
    <button
      type="button"
      class="vault-main-btn"
      disabled={busy}
      onclick={() => void handleMainClick()}
    >
      <span class="vault-icon">
        <Icon icon={locked ? LockIcon : Shield01Icon} size={15} />
      </span>
      <span class="vault-text">
        <span class="vault-title">Özel Alan</span>
        <span class="vault-sub">
          {active ? "Aktif · İzole Oturum" : locked ? "Kilitli · Ayrı Oturum" : "Ayrı Oturum & Geçmiş"}
        </span>
      </span>
    </button>
    <button
      type="button"
      class="vault-lock-btn"
      title={locked ? "Şifreyi değiştir / kaldır" : "Özel alana şifre koy"}
      onclick={() => {
        error = "";
        pinInput = "";
        currentPinInput = "";
        mode = mode === "set-pin" || mode === "remove-pin" ? "idle" : "set-pin";
      }}
    >
      <Icon icon={LockIcon} size={13} />
    </button>
  </div>

  {#if mode === "unlock"}
    <form class="vault-form" onsubmit={submitUnlock}>
      <input
        type="password"
        class="vault-input"
        placeholder="Özel alan şifresi…"
        bind:value={pinInput}
        {@attach (input) => input.focus()}
      />
      <div class="vault-actions">
        <button type="submit" class="vault-btn primary" disabled={busy}>Aç</button>
        <button type="button" class="vault-btn" onclick={() => (mode = "idle")}>İptal</button>
      </div>
    </form>
  {:else if mode === "set-pin"}
    <form class="vault-form" onsubmit={submitSetPin}>
      {#if locked}
        <input
          type="password"
          class="vault-input"
          placeholder="Mevcut şifre…"
          bind:value={currentPinInput}
          {@attach (input) => input.focus()}
        />
      {/if}
      <input
        type="password"
        class="vault-input"
        placeholder={locked ? "Yeni şifre…" : "Şifre belirle…"}
        bind:value={pinInput}
        {@attach (input) => { if (!locked) input.focus() }}
      />
      <div class="vault-actions">
        <button type="submit" class="vault-btn primary" disabled={busy}>Kaydet</button>
        {#if locked}
          <button
            type="button"
            class="vault-btn danger"
            onclick={() => {
              error = "";
              mode = "remove-pin";
            }}
          >
            Kaldır
          </button>
        {/if}
        <button type="button" class="vault-btn" onclick={() => (mode = "idle")}>İptal</button>
      </div>
    </form>
  {:else if mode === "remove-pin"}
    <form class="vault-form" onsubmit={submitRemovePin}>
      <input
        type="password"
        class="vault-input"
        placeholder="Kaldırmak için mevcut şifre…"
        bind:value={currentPinInput}
        {@attach (input) => input.focus()}
      />
      <div class="vault-actions">
        <button type="submit" class="vault-btn danger" disabled={busy}>Şifreyi Kaldır</button>
        <button type="button" class="vault-btn" onclick={() => (mode = "idle")}>İptal</button>
      </div>
    </form>
  {/if}

  {#if error}
    <p class="vault-error" role="alert">{error}</p>
  {/if}
</div>

<style>
  .vault-section {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 4px;
  }

  .vault-divider {
    height: 1px;
    margin: 4px 6px;
    background: var(--color-border, rgba(255, 255, 255, 0.1));
  }

  .vault-row {
    display: flex;
    align-items: center;
    gap: 4px;
    border-radius: 8px;
    padding: 2px;
    transition: background-color 120ms ease;
  }

  .vault-row[data-active] {
    background: rgba(99, 102, 241, 0.18);
  }

  .vault-row:hover {
    background: var(--row-hover, rgba(255, 255, 255, 0.08));
  }

  .vault-main-btn {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 8px;
    border: 0;
    background: transparent;
    color: var(--color-text);
    text-align: left;
    cursor: pointer;
  }

  .vault-icon {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 7px;
    background: rgba(99, 102, 241, 0.22);
    color: #a5b4fc;
    flex: none;
  }

  .vault-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .vault-title {
    font-size: 12.5px;
    font-weight: 600;
    line-height: 1.2;
  }

  .vault-sub {
    font-size: 10.5px;
    color: var(--color-muted);
    line-height: 1.2;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vault-lock-btn {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--color-muted);
    cursor: pointer;
    flex: none;
  }

  .vault-lock-btn:hover {
    background: rgba(255, 255, 255, 0.1);
    color: var(--color-text);
  }

  .vault-form {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 4px 6px 2px;
  }

  .vault-input {
    width: 100%;
    height: 28px;
    padding: 0 8px;
    border-radius: 7px;
    border: 1px solid rgba(255, 255, 255, 0.16);
    background: rgba(0, 0, 0, 0.25);
    color: var(--color-text);
    font-size: 12px;
    outline: none;
  }

  .vault-input:focus {
    border-color: rgba(129, 140, 248, 0.65);
  }

  .vault-actions {
    display: flex;
    gap: 4px;
    justify-content: flex-end;
  }

  .vault-btn {
    height: 24px;
    padding: 0 9px;
    border: 0;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.08);
    color: var(--color-text);
    font-size: 11.5px;
    cursor: pointer;
  }

  .vault-btn.primary {
    background: rgba(99, 102, 241, 0.35);
    color: #e0e7ff;
  }

  .vault-btn.danger {
    background: rgba(239, 68, 68, 0.22);
    color: #fecaca;
  }

  .vault-error {
    margin: 0 6px;
    font-size: 11px;
    color: #f87171;
  }
</style>
