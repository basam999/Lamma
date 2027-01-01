<script lang="ts">
  import { tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { Download, RefreshCw, ShieldCheck } from "@lucide/svelte";

  type Offer = {
    version: string;
    notes?: string;
    notesAr?: string;
    bytes?: number;
  };
  type Progress = {
    stage: "download" | "verify" | "install";
    received: number;
    total: number | null;
  };
  let {
    ar,
    version,
    busy,
    installing = $bindable(false),
  }: {
    ar: boolean;
    version: string;
    busy: boolean;
    installing: boolean;
  } = $props();
  const t = (a: string, b: string) => (ar ? a : b);
  let checking = $state(false);
  let current = $state(false);
  let release = $state<Offer | null>(null);
  let progress = $state<Progress | null>(null);
  let error = $state("");
  let feedback: HTMLDivElement;
  const notes = $derived(
    (ar ? release?.notesAr : release?.notes) || release?.notes || "",
  );
  const total = $derived(progress?.total || release?.bytes);
  const messages = $derived<Record<string, string>>({
    signature: t(
      "تعذّر التحقق من توقيع التحديث أو رقم إصداره. أُلغي التثبيت.",
      "The update signature or version could not be verified. Installation stopped.",
    ),
    download: t(
      "لم يكتمل التنزيل. تحقق من اتصالك وأعد المحاولة.",
      "Download interrupted. Check your connection and try again.",
    ),
    busy: t(
      "انتظر حتى يكتمل النقل قبل التحديث.",
      "Wait for the transfer to finish before updating.",
    ),
    invalid: t("بيانات التحديث غير صالحة.", "Invalid update information."),
    unavailable: t(
      "تعذّر الوصول إلى الإصدار على GitHub. حاول لاحقًا.",
      "Release unavailable on GitHub. Try again later.",
    ),
    expired: t("أعد التحقق من وجود تحديثات.", "Check for updates again."),
    install: t(
      "تعذّر بدء التثبيت. أعد المحاولة.",
      "Could not start the installer. Try again.",
    ),
    network: t(
      "تعذّر التحقق من التحديثات. تأكد من اتصالك بالإنترنت.",
      "Could not check for updates. Check your internet connection.",
    ),
  });

  async function check() {
    if (checking || installing) return;
    checking = true;
    error = "";
    current = false;
    release = null;
    try {
      release = await invoke<Offer | null>("lamma_update");
      current = !release;
    } catch (e) {
      error = String(e);
    } finally {
      checking = false;
      await tick();
      feedback?.scrollIntoView({ block: "nearest" });
    }
  }

  async function install() {
    if (!release || installing || busy) return;
    installing = true;
    progress = { stage: "download", received: 0, total: null };
    error = "";
    let off: (() => void) | undefined;
    try {
      off = await listen<Progress>("update-progress", (event) => {
        progress = event.payload;
      });
      await invoke("install_update", { version: release.version });
    } catch (e) {
      error = String(e);
      release = null;
      progress = null;
    } finally {
      off?.();
      installing = false;
    }
  }
</script>

<section class="update" aria-label={t("التحديثات", "Updates")}>
  <strong dir="ltr">Lamma {version}</strong>
  <button class="secondary" onclick={check} disabled={checking || installing}>
    <RefreshCw size={15} />
    {checking
      ? t("جارٍ التحقق…", "Checking…")
      : t("التحقق من وجود تحديثات", "Check for updates")}
  </button>
  <div class="feedback" aria-live="polite" bind:this={feedback}>
    {#if error}
      <p class="problem" role="alert">{messages[error] || messages.network}</p>
    {:else if current}
      <p class="current">
        <ShieldCheck size={16} />{t("لديك أحدث إصدار.", "You’re up to date.")}
      </p>
    {:else if release}
      <div class="offer">
        <strong>
          {t("يتوفّر إصدار جديد", "New version available")}
          <bdi>{release.version}</bdi>
        </strong>
        {#if notes}<p class="notes">{notes}</p>{/if}
        {#if progress}
          <div class="row">
            <span>
              {progress.stage === "download"
                ? t("جارٍ تنزيل التحديث", "Downloading update")
                : progress.stage === "verify"
                  ? t("جارٍ التحقق من التوقيع", "Verifying signature")
                  : t("جارٍ بدء التثبيت", "Starting installer")}
            </span>
            {#if total && progress.stage === "download"}
              <bdi>
                {Math.min(100, Math.floor((progress.received * 100) / total))}%
              </bdi>
            {/if}
          </div>
          <progress
            aria-label={t("تنزيل التحديث", "Download progress")}
            max={total || 1}
            value={progress.stage === "download" && total
              ? progress.received
              : undefined}
          ></progress>
        {:else}
          <p>
            {busy
              ? messages.busy
              : t(
                  "سيُعاد تشغيل لَمّة بعد التثبيت.",
                  "Lamma will restart after installation.",
                )}
          </p>
          <button class="primary" disabled={busy} onclick={install}>
            <Download size={17} />{t("تنزيل وتثبيت", "Download and install")}
            {#if release.bytes}<bdi dir="ltr">
                ({(release.bytes / 1048576).toFixed(1)} MB)
              </bdi>{/if}
          </button>
          <button class="link" onclick={() => (release = null)}>
            {t("لاحقًا", "Later")}
          </button>
        {/if}
      </div>
    {/if}
  </div>
</section>

<style>
  .feedback {
    width: 100%;
    min-width: 0;
  }
  .feedback:empty {
    display: none;
  }
  .offer {
    display: grid;
    gap: 10px;
    padding: 14px;
    background: var(--soft);
    border: 1px solid var(--line);
    border-radius: 14px;
  }
  .notes {
    white-space: pre-line;
    overflow-wrap: anywhere;
    max-height: 120px;
    overflow: auto;
  }
  .feedback .current {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--green);
  }
  .feedback .problem {
    color: var(--bad);
  }
  .offer .primary {
    margin: 0;
    width: 100%;
    flex-wrap: wrap;
  }
  .offer progress {
    width: 100%;
    accent-color: var(--brand);
  }
  .offer .link {
    justify-self: center;
  }
</style>
