<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { invoke } from "@tauri-apps/api/core";
  import { version } from "../package.json";
  import Updates from "./Updates.svelte";
  import {
    Cable,
    Settings,
    Smartphone,
    Folder,
    ShieldCheck,
    Heart,
    ArrowDownToLine,
    RefreshCw,
    X,
    Check,
    ChevronLeft,
    ChevronRight,
    Image as Photo,
    Video,
    HardDrive,
    CalendarDays,
    Images,
    CircleDot,
  } from "@lucide/svelte";
  import {
    initial,
    KINDS,
    type Screen,
    type Kind,
    type Need,
    type Item,
    type Gallery,
  } from "./model";
  let jpg = $state(localStorage.getItem("jpg") !== "false");
  let mp4 = $state(localStorage.getItem("mp4") !== "false");
  let keep = $state(localStorage.getItem("keep") === "true");
  let reveal = $state(false);
  let flow = $state.raw<Screen>(initial),
    gallery = $state.raw<Gallery | null>(null);
  let ar = $state(localStorage.getItem("language") !== "en"),
    dark = $state(localStorage.getItem("mode") === "dark");
  const wordmark = $derived(
    `/brand/Lamma-${ar ? "Arabic" : "English"}${dark ? "-on-dark" : ""}.svg`,
  );
  const t = (a: string, b: string) => (ar ? a : b);
  let pending = $state(""),
    error = $state(""),
    installing = $state(false);
  let chosen = $state.raw(new Set<string>()),
    mode = $state("new"),
    page = $state(0),
    fav = $state(false),
    reviewing = $state(false);
  let from = $state(""),
    to = $state(""),
    type = $state(""),
    start = $state(""),
    end = $state("");
  let peek = $state<Item | null>(null),
    modal: HTMLDialogElement,
    panel = $state("");
  let speed = $state(0),
    lastTime = 0,
    lastBytes = 0,
    seq = 0,
    previous = "",
    loaded = $state(false);
  const phone = $derived(flow.phone);
  const folder = $derived(flow.folder);
  let library = $state<HTMLElement>();
  let savedTop = 0;
  const labels = $derived({
    photos: t("صور", "Photos"),
    livePhotos: t("صور حية", "Live Photos"),
    videos: t("فيديوهات", "Videos"),
    liveVideos: t("مقاطع الصور الحية", "Live clips"),
    screenshots: t("لقطات الشاشة", "Screenshots"),
    screenRecordings: t("تسجيلات الشاشة", "Screen recordings"),
  });
  const files = $derived(
    (gallery?.items || []).filter(
      (x) =>
        (!type || x.kind === type) &&
        (!fav || x.favorite) &&
        (!from || x.taken >= from) &&
        (!to || x.taken <= to),
    ),
  );
  const fresh = $derived(files.filter((x) => !x.copied));
  const list = $derived(mode === "new" ? fresh : files);
  const slice = $derived(list.slice(page * 32, (page + 1) * 32));
  const groups = $derived([...new Set(slice.map((x) => x.taken.slice(0, 10)))]);
  const selected = $derived(fresh.filter((x) => chosen.has(x.id)));
  const bytes = $derived(selected.reduce((n, x) => n + x.bytes, 0));
  const videos = $derived(
    selected.filter((x) =>
      ["videos", "screenRecordings", "liveVideos"].includes(x.kind),
    ).length,
  );
  function preview(id: string) {
    return (img: HTMLImageElement) => {
      let active = true;
      const ticket = gallery?.ticket;
      const obs = new IntersectionObserver((entries) => {
        if (!entries.some((x) => x.isIntersecting)) return;
        obs.disconnect();
        void invoke<string>("preview", { ticket, id })
          .then((result) => {
            if (active && result) img.src = "data:image/jpeg;base64," + result;
            else img.hidden = true;
          })
          .catch(() => {
            img.hidden = true;
          });
      });
      obs.observe(img);
      return () => {
        active = false;
        obs.disconnect();
      };
    };
  }
  const size = (n: number) =>
    n >= 1073741824
      ? (n / 1073741824).toFixed(2) + " GB"
      : n >= 1048576
        ? (n / 1048576).toFixed(1) + " MB"
        : Math.ceil(n / 1024) + " KB";
  const date = (day: string) =>
    new Date(day + "T12:00").toLocaleDateString(
      ar ? "ar-EG-u-nu-latn" : "en-US",
      { year: "numeric", month: "long", day: "numeric" },
    );
  const isLocked = $derived(flow.scan?.ready && !flow.scan.metadata && !reveal);
  function hint(value?: Need | null) {
    switch (value?.need) {
      case "trust":
        return t(
          "افتح Apple Devices وافتح قفل الآيفون ثم اضغط «وثوق».",
          "Open Apple Devices, unlock the iPhone and tap Trust.",
        );
      case "unlock":
        return t(
          "افتح قفل الآيفون للمتابعة.",
          "Unlock your iPhone to continue.",
        );
      case "replug":
        return t("افصل الآيفون وأعد توصيله.", "Reconnect the iPhone.");
      case "failed":
        return value.reason;
      default:
        return t(
          "وصّل الآيفون بكابل USB وافتح قفل الشاشة. إذا ظهرت رسالة الثقة، اضغط «وثوق».",
          "Connect your iPhone by USB, unlock it and tap Trust if asked.",
        );
    }
  }
  $effect(() => {
    const root = document.documentElement;
    root.dir = ar ? "rtl" : "ltr";
    root.lang = ar ? "ar" : "en";
    localStorage.setItem("jpg", String(jpg));
    localStorage.setItem("mp4", String(mp4));
    localStorage.setItem("keep", String(keep));
    root.classList.toggle("dark", dark);
    localStorage.setItem("language", root.lang);
    localStorage.setItem("mode", dark ? "dark" : "light");
  });
  function land(next: Screen) {
    const returning = !!flow.transfer && !next.transfer;
    flow = next;
    loaded = true;
    if (next.transfer?.active) {
      const now = performance.now();
      if (!lastTime || next.transfer.bytes < lastBytes) {
        lastTime = now;
        lastBytes = next.transfer.bytes;
        speed = 0;
      }
      if (now - lastTime >= 800) {
        const sample =
          ((next.transfer.bytes - lastBytes) * 1000) / (now - lastTime);
        speed = speed ? speed * 0.55 + sample * 0.45 : sample;
        lastTime = now;
        lastBytes = next.transfer.bytes;
      }
    } else {
      lastTime = 0;
    }
    const key =
      next.scan?.ready && next.folder
        ? JSON.stringify([next.scan.ticket, next.folder.path])
        : "";
    if (key !== previous) {
      previous = key;
      reveal = false;
      fav = false;
      const gen = ++seq;
      gallery = null;
      chosen = new Set();
      savedTop = 0;
      page = 0;
      reviewing = false;
      peek = null;
      if (modal?.open && panel !== "settings") modal.close();
      if (key)
        void invoke<Gallery | null>("gallery")
          .then((data) => {
            if (gen === seq && data?.ticket === next.scan?.ticket)
              gallery = data;
          })
          .catch((reason) => {
            if (gen === seq) error = String(reason);
          });
    } else if (gallery && key) {
      const result = next.transfer;
      if (
        result &&
        !result.active &&
        result.ticket === gallery.ticket &&
        result.copiedIds?.length
      ) {
        const copied = new Set(result.copiedIds);
        gallery = {
          ...gallery,
          items: gallery.items.map((item) =>
            copied.has(item.id) ? { ...item, copied: true } : item,
          ),
        };
        chosen = new Set([...chosen].filter((id) => !copied.has(id)));
        page = Math.min(page, Math.max(0, Math.ceil(list.length / 32) - 1));
      }
      if (returning) {
        reviewing = false;
        const position = savedTop;
        void tick().then(() => {
          if (previous === key && !flow.transfer)
            library?.scrollTo(0, position);
        });
      }
    }
  }
  onMount(() => {
    let stopped = false,
      heard = false;
    const off = listen<Screen>("screen", (event) => {
      heard = true;
      if (!stopped) land(event.payload);
    });
    void off
      .then(() => invoke<Screen>("screen"))
      .then((first) => {
        if (!heard && !stopped) land(first);
      })
      .catch((e) => {
        error = String(e);
      });
    const mq = matchMedia("(max-width:920px)");
    const resize = () => {
      reviewing = false;
    };
    mq.addEventListener("change", resize);
    return () => {
      stopped = true;
      void off.then((fn) => fn());
      mq.removeEventListener("change", resize);
    };
  });
  async function send(command: string, args: Record<string, unknown> = {}) {
    if (pending && command !== "cancel_import") return;
    pending = command;
    error = "";
    try {
      await invoke(command, args);
    } catch (e) {
      error = String(e);
    } finally {
      if (pending === command) pending = "";
    }
  }
  function toggle(items: Item[]) {
    const set = new Set(chosen),
      remove = items.every((x) => x.copied || set.has(x.id));
    for (const x of items)
      if (!x.copied) {
        if (remove) set.delete(x.id);
        else set.add(x.id);
      }
    chosen = set;
  }
  function copy() {
    if (!gallery || !selected.length || pending) return;
    if (!reviewing) savedTop = library?.scrollTop ?? 0;
    void send("start_import", {
      selection: {
        ticket: gallery.ticket,
        jpg,
        mp4,
        keep,
        ids: selected.map((x) => x.id),
      },
    });
  }
  function show(kind: string, x: Item | null = null) {
    peek = x;
    panel = kind;
    start = from;
    end = to;
    modal.showModal();
  }
  function setPeriod(days: number) {
    const d = new Date();
    d.setDate(d.getDate() - days + 1);
    from = days
      ? [
          d.getFullYear(),
          String(d.getMonth() + 1).padStart(2, "0"),
          String(d.getDate()).padStart(2, "0"),
        ].join("-") + "T00:00"
      : "";
    to = "";
    page = 0;
    modal.close();
  }
  function broken(e: Event) {
    (e.currentTarget as HTMLImageElement).style.visibility = "hidden";
  }
</script>

<header>
  <div class="bar">
    <div class="group">
      <img class="brand" src={wordmark} alt={t("لَمّة", "Lamma")} />
      <span class="demo" dir="ltr">{version}</span>
    </div>
    <div class="tools">
      {#if phone?.state === "ready"}<div class="device">
          <Smartphone size={19} /><bdi>{phone.name}</bdi><span class="online">
            {t("متصل", "Connected")}
          </span>
        </div>
        <span class="sep"></span>{/if}
      <button
        class="gear"
        onclick={() => show("settings")}
        aria-label={t("الإعدادات", "Settings")}
      >
        <Settings size={19} /><span>{t("الإعدادات", "Settings")}</span>
      </button>
    </div>
  </div>
</header>
{#if error}<div class="failure" role="alert">
    {error}<button onclick={() => (error = "")} aria-label="OK">
      <X size={17} />
    </button>
  </div>{/if}
{#snippet artwork()}
  <div class="devices" aria-hidden="true">
    <img src="/lamma.svg" width="82" height="82" alt="" /><Cable
      size={42}
    /><Smartphone size={76} strokeWidth={1.4} />
  </div>
{/snippet}
{#if flow.transfer?.active}
  {const run = $derived(flow.transfer)}
  <main class="waiting">
    <section class="waitingCard run">
      <div class="runIcon"><ArrowDownToLine size={30} /></div>
      <h2>
        {run.converting
          ? t("جارٍ التحويل", "Converting")
          : t("جارٍ نسخ الملفات", "Copying files")}
      </h2>
      <p>{run.name || "…"}</p>
      <progress max={Math.max(1, run.totalBytes)} value={run.bytes}></progress>
      <div class="row">
        <strong>
          {Math.floor((100 * run.bytes) / Math.max(1, run.totalBytes))}%
        </strong><bdi dir="ltr">{size(run.bytes)} / {size(run.totalBytes)}</bdi>
      </div>
      <div class="metrics">
        <div>
          <span>{t("سرعة النقل", "Transfer speed")}</span><strong dir="ltr">
            {speed ? size(speed) + "/s" : "…"}
          </strong>
        </div>
        <div>
          <span>{t("الوقت المتبقي تقريبًا", "Estimated time left")}</span><strong
            dir="ltr"
          >
            {run.eta == null
              ? "…"
              : Math.floor(run.eta / 60) +
                ":" +
                String(run.eta % 60).padStart(2, "0")}
          </strong>
        </div>
      </div>
      <div class="bottom">
        <button class="secondary" onclick={() => send("cancel_import")}>
          {t("إيقاف النسخ", "Stop copying")}
        </button>
      </div>
    </section>
  </main>
{:else if flow.transfer}
  {const run = $derived(flow.transfer)}
  <main class="waiting">
    <section class="waitingCard">
      <div class="runIcon"><ShieldCheck size={30} /></div>
      <h2>
        {run.end === "done"
          ? t("اكتمل النسخ", "Import complete")
          : t("لم يكتمل النسخ", "Import incomplete")}
      </h2>
      <p>
        {t("العناصر المنسوخة", "Imported items")} · {run.imported} ·
        <bdi>{size(run.bytes)}</bdi>
      </p>
      {#if run.end === "failed"}<p class="error">{run.reason}</p>
      {:else if run.end === "unplugged"}<p>
          {t("انقطع اتصال الآيفون. أعد توصيله.", "Reconnect the iPhone.")}
        </p>
      {:else if run.end === "full"}<p>
          {t("مساحة الحفظ غير كافية.", "Insufficient disk space.")}
        </p>
      {:else if run.end === "busy"}<p>
          {t("المجلد قيد الاستخدام.", "Folder in use.")}
        </p>{/if}

      <div class="bottom resultActions">
        <button
          class="primary"
          disabled={!!pending}
          onclick={() => send("return_to_gallery")}
        >
          {#if ar}<ChevronRight size={18} />{:else}<ChevronLeft
              size={18}
            />{/if}
          {gallery && gallery.ticket === run.ticket
            ? t("العودة للمعرض", "Back to gallery")
            : t("رجوع", "Back")}
        </button>
        <button
          class="secondary"
          disabled={!!pending}
          onclick={() => send("reveal_destination")}
        >
          <Folder size={17} />
          {t("فتح المجلد", "Open folder")}
        </button>
      </div>
      <button
        class="link scanAgain"
        disabled={!!pending}
        onclick={() => send("rescan")}
      >
        <RefreshCw size={15} />{t("إعادة الفحص", "Scan again")}
      </button>
    </section>
  </main>
{:else if !loaded || phone?.state !== "ready"}
  <main class="waiting">
    <section class="waitingCard">
      {@render artwork()}
      <h1>
        {!loaded
          ? "…"
          : phone
            ? t("بانتظار الآيفون", "Waiting for iPhone")
            : t("لا يوجد جهاز متصل", "No device connected")}
      </h1>
      <p>{hint(phone?.state === "waiting" ? phone.need : null)}</p>
      {#if flow.serviceError}<p>
          {t(
            "تأكد من تثبيت Apple Devices أو iTunes وتشغيل خدمة الاتصال.",
            "Check Apple Devices or iTunes and the Apple device service.",
          )}
        </p>
        <small>{flow.serviceError}</small>{/if}
    </section>
  </main>
{:else if !flow.scan?.ready}
  <main class="waiting">
    <section class="waitingCard scanner">
      {@render artwork()}
      <h1>{t("جارٍ فحص الآيفون", "Scanning iPhone")}</h1>
      {#if flow.scan?.failure}<p>{flow.scan.failure}</p>
        <button class="secondary" onclick={() => send("rescan")}>
          {t("إعادة الفحص", "Retry")}
        </button>{:else}
        <p>
          {t(
            "ستظهر خيارات النسخ بعد اكتمال الفحص.",
            "Import options appear after the scan.",
          )}
        </p>
        <div class="scanInfo">
          <div class="row">
            <strong>
              {flow.scan?.phase === "checking-edits"
                ? t("مراجعة التعديلات", "Checking edits")
                : flow.scan?.phase === "reading-photos"
                  ? t("قراءة التفاصيل", "Reading details")
                  : t("البحث عن الوسائط", "Finding media")}
            </strong><span>{flow.scan?.seen || 0}</span>
          </div>
          <progress></progress>
        </div>
      {/if}
    </section>
  </main>
{:else if !folder}
  <main class="waiting">
    <section class="waitingCard">
      <div class="runIcon"><Folder size={28} /></div>
      <h2>{t("اختر مجلد الحفظ", "Choose destination")}</h2>
      {#if flow.suggested}
        <p><bdi dir="ltr">{flow.suggested}</bdi></p>
        <div class="bottom">
          <button
            class="primary"
            onclick={() => send("use_suggested_destination")}
          >
            {t("استخدام هذا المجلد", "Use this folder")}
          </button>
        </div>
      {/if}
      <button class="link pick" onclick={() => send("choose_destination")}>
        {t("تحديد مجلد آخر", "Choose another folder")}
      </button>
    </section>
  </main>
{:else if isLocked || !gallery}
  <main class="waiting">
    <section class="waitingCard">
      {#if isLocked}<h2>
          {t(
            "تعذر تحديد الصور المخفية",
            "Hidden photos could not be identified",
          )}
        </h2>
        <p>
          {t(
            "بيانات مكتبة الصور غير متاحة. إذا تابعت، قد تظهر صور مخفية ولن تتوفر المفضلة.",
            "Photo metadata is unavailable. Continuing may show hidden photos. Favorites will be unavailable.",
          )}
        </p>
        <button class="secondary" onclick={() => (reveal = true)}>
          {t("متابعة وعرض الملفات", "Continue and show files")}
        </button>
      {:else if !error}<progress></progress>{/if}
      <button class="link pick" onclick={() => send("rescan")}>
        {t("إعادة الفحص", "Rescan")}
      </button>
    </section>
  </main>
{/if}
{#if gallery && folder && flow.scan?.ready && !isLocked}
  <main class={{ shell: true, reviewing }} hidden={!!flow.transfer}>
    <section class="library" bind:this={library}>
      <div class="top">
        <div class="row heading">
          <h1>{t("معرض الآيفون", "iPhone gallery")}</h1>
          <div class="segment">
            <button
              aria-pressed={mode === "new"}
              onclick={() => {
                mode = "new";
                page = 0;
              }}
            >
              {t("الجديد", "New")}
              {fresh.length}
            </button>
            <button
              aria-pressed={mode === "all"}
              onclick={() => {
                mode = "all";
                page = 0;
              }}
            >
              {t("الكل", "All")}
              {files.length}
            </button>
          </div>
        </div>
        <div class="row filters">
          <div class="group">
            <button
              class={{ chip: true, active: !!from || !!to }}
              onclick={() => show("date")}
            >
              <CalendarDays size={16} />{from || to
                ? t("فترة محددة", "Custom dates")
                : t("أي تاريخ", "Any date")}
            </button>
            <button
              class={{ chip: true, active: !!type }}
              onclick={() => show("media")}
            >
              <Images size={17} />{type
                ? labels[type as Kind]
                : t("كل الوسائط", "All media")}
            </button>
            <button
              class={{ chip: true, active: fav }}
              disabled={!flow.scan.metadata}
              onclick={() => {
                fav = !fav;
                page = 0;
              }}
            >
              <Heart size={16} />{t("المفضلة فقط", "Favorites only")}
            </button>
          </div>
          <div class="group actions">
            <button
              class="link"
              disabled={!fresh.length}
              onclick={() => toggle(fresh)}
            >
              {selected.length && selected.length === fresh.length
                ? t("إلغاء التحديد", "Deselect all")
                : t("تحديد الكل", "Select all")}
            </button>
            <button
              class="iconBtn"
              onclick={() => send("rescan")}
              title={t("إعادة الفحص", "Scan again")}
              aria-label={t("إعادة الفحص", "Scan again")}
            >
              <RefreshCw size={17} />
            </button>
          </div>
        </div>
        {#if list.length > 32}
          <div class="row pager">
            <button
              class="link"
              disabled={!page}
              onclick={() => {
                page--;
                document.querySelector(".library")?.scrollTo(0, 0);
              }}
            >
              {t("السابق", "Previous")}
            </button>
            <bdi dir="ltr">{page + 1} / {Math.ceil(list.length / 32)}</bdi>
            <button
              class="link"
              disabled={(page + 1) * 32 >= list.length}
              onclick={() => {
                page++;
                document.querySelector(".library")?.scrollTo(0, 0);
              }}
            >
              {t("التالي", "Next")}
            </button>
          </div>
        {/if}
      </div>
      {#if flow.scan.missed || !flow.scan.metadata}<p class="sub">
          {t(
            "قد تكون بعض الأصول أو التعديلات غير متاحة. راجع الملفات قبل الاعتماد على النسخة.",
            "Some originals or edits may be unavailable. Review the copied files.",
          )}
        </p>{/if}
      {#if !list.length}<div class="empty">
          <Images size={35} />
          <h2>{t("لا توجد عناصر مطابقة", "No matching items")}</h2>
          <button
            class="link"
            onclick={() => {
              type = "";
              from = "";
              to = "";
              fav = false;
              page = 0;
              mode = "all";
            }}
          >
            {t("عرض الكل", "Show all")}
          </button>
        </div>{/if}
      <div class="feeds">
        {#each groups as day}
          {const today = $derived(slice.filter((x) => x.taken.startsWith(day)))}
          {const dayItems = $derived(
            fresh.filter((x) => x.taken.startsWith(day)),
          )}
          <button
            class="dateBtn"
            disabled={!dayItems.length}
            onclick={() => toggle(dayItems)}
          >
            <span
              class={{
                box: true,
                filled:
                  dayItems.length > 0 &&
                  dayItems.every((x) => chosen.has(x.id)),
              }}
            >
              {#if dayItems.length && dayItems.every( (x) => chosen.has(x.id) )}<Check
                  size={14}
                />{/if}
            </span>{date(day)}
          </button>
          <div class="grid">
            {#each today as item (item.id)}
              {const picked = $derived(chosen.has(item.id) && !item.copied)}
              <div class={{ tile: true, selected: picked, old: item.copied }}>
                <button
                  class="thumb"
                  title={item.name}
                  aria-label={item.name}
                  onclick={() => show("view", item)}
                >
                  <span class="fallback"><Photo size={28} /></span>
                  <img
                    loading="lazy"
                    {@attach preview(item.id)}
                    alt=""
                    onerror={broken}
                  />
                </button>
                <button
                  class={{ tick: true, oldTick: item.copied }}
                  aria-pressed={picked}
                  aria-label={t("تحديد ", "Select ") + item.name}
                  disabled={item.copied}
                  onclick={() => toggle([item])}
                >
                  {#if picked || item.copied}<Check size={15} />{/if}
                </button>
                <div class="meta">
                  {#if item.favorite}<Heart
                      fill="white"
                      size={16}
                    />{:else}<span></span>{/if}
                  <b dir="ltr">
                    {#if item.copied}{t(
                        "منسوخ",
                        "Copied",
                      )}{:else if item.kind === "livePhotos"}<CircleDot
                        size={13}
                      /> LIVE{:else}{item.name.split(".").at(-1)}{/if}
                  </b>
                </div>
              </div>
            {/each}
          </div>
        {/each}
      </div>
    </section>
    <div class="side">
      <button class="back link" onclick={() => (reviewing = false)}>
        {t("العودة للمعرض", "Back to gallery")}
      </button>
      <aside>
        <div class="row">
          <h2>{t("ملخّص النسخ", "Import summary")}</h2>
          <button class="link small" onclick={() => (chosen = new Set())}>
            {t("مسح التحديد", "Clear")}
          </button>
        </div>
        <div class="stats">
          <div>
            <strong>{selected.length - videos}</strong><span>
              <Photo size={15} />{t("صور", "Photos")}
            </span>
          </div>
          <div>
            <strong>{videos}</strong><span>
              <Video size={15} />{t("فيديو", "Videos")}
            </span>
          </div>
          <div>
            <strong><bdi>{size(bytes)}</bdi></strong><span>
              <HardDrive size={15} />{t("الحجم", "Size")}
            </span>
          </div>
        </div>
        <div class="dest">
          <h3>{t("حفظ في", "Save to")}</h3>
          <button class="path" onclick={() => send("choose_destination")}>
            <Folder size={19} /><bdi dir="ltr">{folder.path}</bdi>
          </button>
          <p>
            {folder.free > 1e16
              ? t("المساحة غير معروفة", "Free space unknown")
              : size(folder.free) + " " + t("متاحة", "available")}
          </p>
        </div>
        <div class="settings">
          <button class="setting" onclick={() => show("layout")}>
            <Folder size={18} />
            <div>
              {t("تنظيم الملفات وتسميتها", "File names and folders")}<small>
                {folder.layout === "plain"
                  ? t(
                      "مجلد واحد · الاسم الأصلي",
                      "Single folder · original name",
                    )
                  : folder.layout === "months"
                    ? t("السنة والشهر", "Year and month")
                    : t("بالتاريخ والوقت", "Date and time")}
              </small>
            </div>
            {#if ar}<ChevronLeft size={16} />{:else}<ChevronRight
                size={16}
              />{/if}
          </button>
          <button class="setting" onclick={() => send("reveal_destination")}>
            <HardDrive size={18} />
            <div>{t("فتح مجلد الحفظ", "Open destination")}</div>
          </button>
        </div>
        <button
          class="primary"
          disabled={!selected.length || bytes > folder.free || !!pending}
          onclick={copy}
        >
          <ArrowDownToLine size={20} />{t("نسخ المحدد", "Copy selected")} ({selected.length})
        </button>
        {#if jpg || mp4}<p class="safe" dir="ltr">
            {[jpg ? "HEIC → JPG" : "", mp4 ? "MOV → MP4" : ""]
              .filter(Boolean)
              .join(" · ")}
          </p>{/if}
        <p class="safe">
          {bytes > folder.free
            ? t("المساحة غير كافية", "Insufficient space")
            : chosen.size > selected.length
              ? t(
                  "سيتم نسخ المحدد ضمن الفلتر الحالي فقط",
                  "Only selected items within the filter will be copied",
                )
              : t(
                  "تبقى الملفات الأصلية على الآيفون",
                  "Originals stay on your iPhone",
                )}
        </p>
      </aside>
    </div>
    <div class="dock">
      <bdi>{size(bytes)}</bdi><button
        class="primary"
        onclick={() => {
          savedTop = library?.scrollTop ?? 0;
          reviewing = true;
        }}
      >
        {t("مراجعة ونسخ", "Review and copy")} ({selected.length})
      </button>
    </div>
  </main>
{/if}
<dialog
  bind:this={modal}
  oncancel={(event) => {
    if (installing) event.preventDefault();
  }}
  onclose={() => (peek = null)}
  class={{ viewer: panel === "view" }}
>
  <div class="row dialogTitle">
    <h2>
      {panel === "settings"
        ? t("الإعدادات", "Settings")
        : panel === "view"
          ? peek?.name
          : panel === "date"
            ? t("تاريخ الالتقاط", "Date taken")
            : panel === "media"
              ? t("نوع الوسائط", "Media type")
              : t("تنظيم الملفات", "File organization")}
    </h2>
    <button
      class="iconBtn"
      onclick={() => modal.close()}
      disabled={installing}
      aria-label={t("إغلاق", "Close")}
    >
      <X size={18} />
    </button>
  </div>
  {#if panel === "settings"}
    <div class="prefTitle">اللغة · Language</div>
    <div class="prefs">
      <button class="choice" aria-pressed={ar} onclick={() => (ar = true)}>
        العربية
      </button><button
        class="choice"
        aria-pressed={!ar}
        onclick={() => (ar = false)}
      >
        English
      </button>
    </div>
    <div class="prefTitle">{t("المظهر", "Appearance")}</div>
    <div class="prefs">
      <button
        class="choice"
        aria-pressed={!dark}
        onclick={() => (dark = false)}
      >
        {t("فاتح", "Light")}
      </button><button
        class="choice"
        aria-pressed={dark}
        onclick={() => (dark = true)}
      >
        {t("داكن", "Dark")}
      </button>
    </div>
    <div class="prefTitle">{t("التحويل أثناء النسخ", "Convert on import")}</div>
    <label class="conversion">
      <input type="checkbox" bind:checked={jpg} /><bdi dir="ltr">
        HEIC → JPG
      </bdi>
    </label>
    <label class="conversion">
      <input type="checkbox" bind:checked={mp4} /><bdi dir="ltr">MOV → MP4</bdi>
    </label>
    {#if mp4}<small>
        {t(
          "تحويل الفيديو يتطلب FFmpeg على الكمبيوتر.",
          "Video conversion requires FFmpeg on this PC.",
        )}
      </small>{/if}
    <label class="conversion">
      <input type="checkbox" bind:checked={keep} disabled={!jpg && !mp4} />{t(
        "حفظ نسخة أصلية أيضًا",
        "Also save the original",
      )}
    </label>
    <Updates
      {ar}
      {version}
      busy={!!flow.transfer?.active || pending === "start_import"}
      bind:installing
    />
    <button class="primary" disabled={installing} onclick={() => modal.close()}>
      {t("تم", "Done")}
    </button>
  {:else if panel === "date"}
    <div class="rangeOptions">
      {#each [0, 7, 30, 365] as n}<button
          class="choice"
          onclick={() => setPeriod(n)}
        >
          {!n
            ? t("أي تاريخ", "Any date")
            : t("آخر " + n + " يوم", "Last " + n + " days")}
        </button>{/each}
    </div>
    <label class="field">
      {t("من", "From")}<input
        type="datetime-local"
        dir="ltr"
        bind:value={start}
      />
    </label>
    <label class="field">
      {t("إلى", "To")}<input type="datetime-local" dir="ltr" bind:value={end} />
    </label>
    <button
      class="primary"
      disabled={!!(start && end && start > end)}
      onclick={() => {
        from = start;
        to = end;
        page = 0;
        modal.close();
      }}
    >
      {t("تطبيق", "Apply")}
    </button>
  {:else if panel === "media"}
    <div class="rangeOptions">
      <button
        class="choice"
        aria-pressed={!type}
        onclick={() => {
          type = "";
          page = 0;
          modal.close();
        }}
      >
        {t("كل الوسائط", "All media")}
      </button>
      {#each KINDS as k}
        <button
          class="choice"
          aria-pressed={type === k}
          onclick={() => {
            type = k;
            page = 0;
            modal.close();
          }}
        >
          {labels[k]}
        </button>
      {/each}
    </div>
  {:else if panel === "layout" && folder}
    {#each ["plain", "months", "dates"] as layout, i}
      <button
        class="choice layout"
        aria-pressed={layout === folder.layout}
        onclick={() => {
          modal.close();
          void send("set_layout", { layout });
        }}
      >
        {[
          t("مجلد واحد · الاسم الأصلي", "Single folder · original name"),
          t("السنة والشهر", "Year and month"),
          t("التاريخ والوقت والاسم", "Date, time and name"),
        ][i]}
      </button>
    {/each}
    <p class="sub">
      {t(
        "عند تطابق الأسماء يُضاف رقم لحفظ الملفين.",
        "A number is added when names collide.",
      )}
    </p>
  {:else if panel === "view" && peek}
    {const item = $derived(peek)}
    <div class="frame">
      <img {@attach preview(item.id)} alt={item.name} onerror={broken} />
    </div>
    <div class="row viewerFoot">
      <span>
        <bdi>{item.taken.replace("T", " ")}</bdi> · {labels[item.kind]}
      </span>
      <button
        class="secondary"
        disabled={item.copied}
        onclick={() => toggle([item])}
      >
        {item.copied
          ? t("منسوخ", "Copied")
          : chosen.has(item.id)
            ? t("إلغاء التحديد", "Deselect")
            : t("تحديد", "Select")}
      </button>
    </div>
  {/if}
</dialog>
