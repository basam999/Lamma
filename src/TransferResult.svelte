<script lang="ts">
  import {
    ArrowLeft,
    ArrowRight,
    ArrowRightLeft,
    Cable,
    Check,
    ChevronDown,
    CircleAlert,
    Folder,
    HardDrive,
    Images,
    Pause,
    Play,
    RefreshCw,
    ShieldCheck,
    Timer,
    Video,
  } from "@lucide/svelte";
  import type { FailedFile, ImportResult, Screen } from "./model";

  let {
    run,
    resume,
    hasGallery,
    ar,
    size,
    send,
    busy,
  }: {
    run: ImportResult;
    resume: Screen["resume"];
    hasGallery: boolean;
    ar: boolean;
    size: (bytes: number) => string;
    send: (command: string) => Promise<void>;
    busy: boolean;
  } = $props();

  const t = (a: string, b: string) => (ar ? a : b);
  const number = new Intl.NumberFormat("en-US");
  const count = (n: number) => number.format(n);
  const done = $derived(run.end === "done");
  const away = $derived(!done && resume !== "ready");
  const retry = $derived(!run.remaining && run.failed > 0);
  const ready = $derived(run.end === "unplugged" && !away);
  const issue = $derived(!done && !ready && !away && run.end !== "stopped");
  const title = $derived(
    done
      ? t("اكتمل النسخ", "Import complete")
      : away
        ? t("بانتظار الآيفون", "Waiting for iPhone")
        : ready
          ? t("جاهز لاستئناف النقل", "Ready to resume")
          : run.end === "stopped"
            ? t("توقف النسخ", "Copying stopped")
            : run.end === "full"
              ? t("مساحة الحفظ غير كافية", "Not enough disk space")
              : run.end === "destination"
                ? t("تعذّرت الكتابة في المجلد", "Cannot save to this folder")
                : run.imported
                  ? t("اكتمل النسخ جزئيًا", "Some files need attention")
                  : t("تعذّر نسخ الملفات", "Couldn’t copy files"),
  );
  const guidance = $derived(
    away
      ? resume === "other"
        ? t(
            "هذا آيفون مختلف. وصّل الآيفون الذي بدأت منه النقل.",
            "This is a different iPhone. Connect the one you started with.",
          )
        : resume === "locked"
          ? t(
              "افتح قفل الآيفون واضغط «وثوق» إذا ظهر الطلب.",
              "Unlock your iPhone and tap Trust if prompted.",
            )
          : t(
              "انقطع الاتصال. أبقِ لَمّة مفتوحًا وأعد توصيل الآيفون نفسه.",
              "Connection lost. Keep Lamma open and reconnect the same iPhone.",
            )
      : ready
        ? t(
            "عاد الاتصال. سنكمل من أول ملف لم يكتمل نسخه.",
            "Reconnected. Copying will continue from the first unfinished file.",
          )
        : run.end === "full"
          ? t(
              "وفّر مساحة في مجلد الحفظ ثم استأنف النقل.",
              "Free up space in the destination, then resume.",
            )
          : run.end === "destination"
            ? t(
                "تأكد من اتصال القرص وإمكانية الكتابة في المجلد ثم أعد المحاولة.",
                "Check that the drive is connected and the folder is writable, then try again.",
              )
            : "",
  );
  const reasons = $derived<Record<FailedFile["code"], string>>({
    changed: t(
      "تغيّر الملف بعد الفحص. أعد الفحص لتحديثه.",
      "The file changed. Scan again to refresh it.",
    ),
    read: t(
      "تعذّرت قراءة الملف من الآيفون.",
      "Couldn’t read this file from the iPhone.",
    ),
    integrity: t("لم يجتز الملف فحص السلامة.", "The integrity check failed."),
    photo: t(
      "تعذّر تحويل الصورة إلى JPG.",
      "Couldn’t convert the photo to JPG.",
    ),
    video: t(
      "تعذّر التحويل إلى MP4. تحقق من توفر FFmpeg.",
      "MP4 conversion failed. Check that FFmpeg is installed.",
    ),
  });

  function duration(ms: number) {
    if (ms > 0 && ms < 1000) return t("أقل من ثانية", "< 1 s");
    const seconds = Math.floor(ms / 1000);
    const parts = [Math.floor(seconds / 60) % 60, seconds % 60];
    if (seconds >= 3600) parts.unshift(Math.floor(seconds / 3600));
    return parts.map((part) => String(part).padStart(2, "0")).join(":");
  }

  const metrics = $derived([
    { icon: Images, label: t("الصور", "Photos"), value: count(run.photos) },
    { icon: Video, label: t("الفيديوهات", "Videos"), value: count(run.videos) },
    {
      icon: ArrowRightLeft,
      label: t("تم تحويلها", "Converted"),
      value: count(run.converted),
    },
    {
      icon: ShieldCheck,
      label: t("تم التحقق منها", "Verified"),
      value: count(run.verified),
    },
    {
      icon: HardDrive,
      label: t("حجم النقل", "Transferred"),
      value: size(run.bytes),
    },
    {
      icon: Timer,
      label: t("مدة النقل", "Transfer time"),
      value: duration(run.elapsedMs),
    },
  ]);

  let limit = $state(10);
  let confirmLeave = $state(false);
  const backLabel = $derived(
    hasGallery
      ? t("العودة للمعرض", "Back to gallery")
      : done
        ? t("رجوع", "Back")
        : t("إنهاء الدفعة", "End this batch"),
  );
</script>

<main class="waiting results">
  <section class="report" aria-labelledby="outcome">
    <div class={{ summary: true, issue, away }}>
      <span class="badge" aria-hidden="true">
        {#if done}<Check size={30} strokeWidth={2.6} />
        {:else if away}<Cable size={28} />
        {:else if ready}<Play size={24} />
        {:else if issue}<CircleAlert size={28} />
        {:else}<Pause size={24} />{/if}
      </span>
      <div aria-live="polite">
        <h1 id="outcome">{title}</h1>
        <p>
          {t("تم نسخ", "Copied")} <bdi>{count(run.imported)}</bdi>
          {t("من أصل", "of")} <bdi>{count(run.total)}</bdi>
          {t("ملف", run.total === 1 ? "file" : "files")}
          {#if run.skipped}
            · {t("منسوخة مسبقًا", "Already copied")}
            <bdi>{count(run.skipped)}</bdi>{/if}
        </p>
      </div>
    </div>

    {#if !done}
      <progress
        value={run.imported + run.skipped}
        max={Math.max(1, run.total)}
        aria-label={t("تقدم النسخ", "Copy progress")}
      ></progress>
    {/if}
    {#if guidance}<p class="notice">{guidance}</p>{/if}

    <dl class="breakdown">
      {#each metrics as metric}
        <div>
          <dt><metric.icon size={16} aria-hidden="true" />{metric.label}</dt>
          <dd><bdi dir="ltr">{metric.value}</bdi></dd>
        </div>
      {/each}
    </dl>

    {#if run.failed}
      <details class="issues">
        <summary>
          <CircleAlert size={17} />
          <span>
            {t("ملفات تعذّر نسخها", "Files that couldn’t be copied")} ({count(
              run.failed,
            )})
          </span>
          <ChevronDown size={16} />
        </summary>
        <ul>
          {#each run.failures.slice(0, limit) as file}
            <li>
              <bdi dir="auto">{file.name}</bdi><span>{reasons[file.code]}</span>
            </li>
          {/each}
        </ul>
        {#if run.failed > limit}
          <button class="link more" onclick={() => (limit += 20)}>
            {t("عرض المزيد", "Show more")}
          </button>
        {/if}
      </details>
    {/if}

    {#if confirmLeave}
      <div class="confirm">
        <p>
          {t(
            "إنهاء هذه الدفعة يلغي الاستئناف. تبقى الملفات المنسوخة في مجلد الحفظ.",
            "Ending this batch clears the resume point. Files already copied stay in your folder.",
          )}
        </p>
        <button class="secondary" onclick={() => (confirmLeave = false)}>
          {t("إلغاء", "Cancel")}
        </button>
        <button
          class="link leave"
          disabled={busy}
          onclick={() => send("return_to_gallery")}
        >
          {t("إنهاء الدفعة", "End batch")}
        </button>
      </div>
    {:else}
      <div class="resultActions">
        {#if done}
          <button
            class="primary"
            disabled={busy}
            onclick={() => send("return_to_gallery")}
          >
            {#if ar}<ArrowRight size={18} />{:else}<ArrowLeft size={18} />{/if}
            {backLabel}
          </button>
        {:else}
          <button
            class="primary resume"
            disabled={busy || away}
            onclick={() => send("resume_import")}
          >
            {#if retry}
              <RefreshCw size={17} />{t(
                "إعادة محاولة النسخ",
                "Retry failed files",
              )} ({count(run.failed)})
            {:else}
              <Play size={17} />{t("استئناف النقل", "Resume transfer")} ({count(
                run.remaining,
              )})
            {/if}
          </button>
        {/if}
        <button
          class="secondary"
          disabled={busy}
          onclick={() => send("reveal_destination")}
        >
          <Folder size={17} />{t("فتح المجلد", "Open folder")}
        </button>
      </div>
      {#if done || (retry && hasGallery)}
        <button
          class="link scanAgain"
          disabled={busy}
          onclick={() => send("rescan")}
        >
          <RefreshCw size={14} />{t("إعادة الفحص", "Scan again")}
        </button>
      {/if}
      {#if !done}
        <button
          class="link backToGallery"
          disabled={busy}
          onclick={() => {
            if (hasGallery) void send("return_to_gallery");
            else confirmLeave = true;
          }}
        >
          {backLabel}
        </button>
      {/if}
    {/if}
  </section>
</main>

<style>
  .results {
    padding-block: clamp(14px, 3.5vh, 40px);
  }
  .report {
    background: var(--paper);
    width: min(608px, 100%);
    min-width: 0;
    border-radius: 26px;
    padding: clamp(22px, 4vh, 36px) clamp(20px, 4vw, 36px) 20px;
    border: 1px solid var(--line);
    box-shadow: 0 18px 62px #0934270e;
    text-align: center;
  }
  .summary {
    display: grid;
    justify-items: center;
    gap: 16px;
  }
  .badge {
    display: grid;
    place-items: center;
    border-radius: 50%;
    width: 56px;
    height: 56px;
    background: var(--press);
    box-shadow: 0 0 0 7px var(--mint);
    color: white;
  }
  .issue .badge,
  .away .badge {
    background: var(--amber);
    color: var(--warn);
    box-shadow: none;
  }
  h1 {
    font-size: clamp(21px, 3.4vw, 27px);
    line-height: 1.4;
    margin-bottom: 4px;
  }
  p {
    color: var(--sub);
    font-size: 15px;
  }
  .summary bdi {
    color: var(--text);
    font-weight: 600;
  }
  progress {
    height: 7px;
    margin-top: 16px;
    display: block;
  }
  .notice {
    margin-top: 12px;
    line-height: 1.65;
    font-size: 14px;
  }
  .breakdown {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    background: var(--soft);
    border-radius: 16px;
    margin: 22px 0;
    padding: 4px 12px;
  }
  .breakdown div {
    padding: 15px 3px;
  }
  .breakdown div:nth-child(n + 4) {
    border-top: 1px solid var(--line);
  }
  dt {
    color: var(--sub);
    font-size: 13px;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }
  dt :global(svg) {
    color: var(--brand);
    flex-shrink: 0;
  }
  dd {
    margin: 4px 0 0;
    font-size: clamp(17px, 2.8vw, 21px);
    font-weight: 600;
    line-height: 1.35;
    overflow-wrap: anywhere;
  }
  .issues {
    margin: -6px 0 20px;
    border-radius: 12px;
    font-size: 14px;
    text-align: start;
    background: var(--amber);
    color: var(--warn);
  }
  summary {
    cursor: pointer;
    padding: 13px 15px;
    display: flex;
    align-items: center;
    gap: 9px;
    font-weight: 600;
    list-style: none;
  }
  summary span {
    flex: 1;
  }
  details[open] summary :global(svg:last-child) {
    transform: rotate(180deg);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0 16px 8px;
    max-height: 182px;
    overflow-y: auto;
  }
  li {
    border-top: 1px solid color-mix(in srgb, currentColor 14%, transparent);
    padding: 9px 0;
    overflow-wrap: anywhere;
  }
  li bdi {
    font-weight: 600;
    color: var(--text);
  }
  li span {
    display: block;
    font-size: 13px;
  }
  .more {
    margin: 0 16px 12px;
  }
  .resultActions {
    display: grid;
    gap: 12px;
    grid-template-columns: minmax(0, 1.4fr) minmax(0, 1fr);
  }
  .resultActions button {
    margin: 0;
    width: 100%;
  }
  .report .secondary {
    min-height: 47px;
    border-radius: 12px;
    font-size: 15px;
  }
  .backToGallery,
  .scanAgain {
    margin-top: 14px;
    padding: 6px 12px;
    color: var(--sub);
  }
  .confirm p {
    margin-bottom: 16px;
  }
  .leave {
    margin-inline-start: 24px;
    color: var(--bad);
  }
  @media (max-width: 550px) {
    .report {
      padding-inline: 16px;
      border-radius: 20px;
    }
    dt {
      font-size: 12px;
      gap: 4px;
    }
    .breakdown {
      padding-inline: 4px;
    }
    dd {
      font-size: 16px;
    }
    .resultActions {
      gap: 8px;
    }
    .resultActions .primary,
    .report .secondary {
      font-size: 14px;
      padding-inline: 8px;
      gap: 5px;
    }
  }
  @media (max-width: 390px) {
    dt {
      flex-direction: column;
    }
    .resultActions {
      grid-template-columns: 1fr;
    }
  }
  @media (max-height: 640px) {
    .summary {
      gap: 10px;
    }
    .badge {
      width: 43px;
      height: 43px;
      box-shadow: none;
    }
    .report {
      padding-block: 16px 10px;
    }
    .breakdown {
      margin-block: 14px;
    }
    .breakdown div {
      padding-block: 9px;
    }
    .backToGallery,
    .scanAgain {
      margin-top: 7px;
    }
  }
  @media (max-height: 540px) {
    .results {
      padding-block: 10px;
    }
    .summary {
      display: flex;
      text-align: start;
    }
    .badge {
      flex: none;
    }
    .notice,
    progress {
      margin-top: 8px;
    }
    .notice {
      font-size: 13px;
    }
    .breakdown {
      margin-block: 10px;
    }
    .issues {
      margin: 0 0 12px;
    }
  }
</style>
