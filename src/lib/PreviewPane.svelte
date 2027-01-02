<script lang="ts">
  import { debugLog } from "./api";
  import { formatSize } from "./format";
  import { t } from "./i18n";
  import { isExtractable, isUnity } from "./list";
  import PdfView from "./PdfView.svelte";
  import type { Entry, PreviewState } from "./types";

  let {
    view,
    visible,
    bodyEl = $bindable(null),
    onclose,
    onopen,
    onhex,
    onextract,
    onunpackunity,
    ondeletekey,
    autoplayVideo,
    poster = null,
  }: {
    view: PreviewState;
    visible: boolean;
    bodyEl?: HTMLElement | null;
    onclose: () => void;
    onopen: (entry: Entry, remember: boolean) => void;
    onhex: (entry: Entry, remember: boolean) => void;
    onextract: (entry: Entry) => void;
    onunpackunity: (entry: Entry) => void;
    ondeletekey: () => void;
    autoplayVideo: boolean;
    poster?: string | null;
  } = $props();

  let remember = $state(false);
  let mediaEl = $state<HTMLVideoElement | null>(null);
  let mediaSrc = $state<string | null>(null);
  let mediaLoop = $state(false);
  let loadedUrl: string | null = null;
  /// Элемент, на который указывает loadedUrl: после {#key}-пересоздания
  /// <video> тот же URL нужно ставить в новый элемент заново.
  let loadedElement: HTMLVideoElement | null = null;
  /// Перезагрузки и отказ должны переживать пересоздание <video> на
  /// macOS (reloadSource увеличивает mediaEpoch, эффект запускается
  /// заново для того же URL и не должен обнулять лимит попыток).
  let reloadUrl: string | null = null;
  let reloadAttempts = 0;
  let reloadFailed = false;
  /// На WKWebView элемент <video> нельзя надёжно «переливать» тем же
  /// элементом: после замены src слой видео может остаться в старом
  /// размере (кадр рисуется в углу чёрного прямоугольника). На macOS
  /// источник меняем через пересоздание элемента ({#key}).
  const MAC_WEBVIEW = /Macintosh/.test(navigator.userAgent);
  /// WebKitGTK (только Linux): у него свойство паузы буферизации — см.
  /// комментарий у `loopPolicyApplied` в обработчике плеера.
  const LINUX_WEBKIT = /Linux/.test(navigator.userAgent) && !MAC_WEBVIEW;
  let mediaEpoch = $state(0);
  /// Пока идёт подготовка/первый кадр — поверх видео показываем постер.
  let starting = $state(false);
  let starterTimer: ReturnType<typeof setTimeout> | null = null;
  /// Пауза играющего видео на Wayland/WebKitGTK иногда блокирует отрисовку
  /// на 1–2 с: если вызвать pause() сразу при уходе с видео, новый файл
  /// (например, webp) уже лежит в DOM, но не показывается до конца
  /// блокировки. Поэтому звук гасим сразу, а pause() — только после кадра,
  /// где новый файл уже нарисован.
  let stopFrame: number | null = null;
  let stopTimer: ReturnType<typeof setTimeout> | null = null;

  function cancelScheduledStop() {
    if (stopFrame !== null) {
      cancelAnimationFrame(stopFrame);
      stopFrame = null;
    }
    if (stopTimer !== null) {
      clearTimeout(stopTimer);
      stopTimer = null;
    }
  }

  function scheduleStop(element: HTMLVideoElement) {
    cancelScheduledStop();
    // Уже на паузе — блокировки не будет, останавливать нечего.
    if (element.paused) return;
    stopFrame = requestAnimationFrame(() => {
      stopFrame = requestAnimationFrame(() => {
        stopFrame = null;
        stopTimer = setTimeout(() => {
          stopTimer = null;
          // За это время мог открыться другой файл: чужой элемент не трогаем.
          if (!videoActive && mediaEl === element) element.pause();
        }, 120);
      });
    });
  }

  const mediaPayload = $derived(
    view.status === "open" && view.payload.kind === "media" ? view.payload : null,
  );
  const videoActive = $derived(mediaPayload?.video === true);
  /// Рамку с <video> и подложкой-постером показываем только пока реально
  /// играем видео или ждём его первый кадр по постеру. Иначе (confirm,
  /// error, текст, картинка) рамка осталась бы на экране с последним
  /// кадром предыдущего видео — выглядит как «залипший кэш» в превью.
  const showMedia = $derived(
    videoActive || (view.status === "loading" && poster !== null),
  );
  const preparing = $derived(view.status === "loading" || starting);
  const mediaUnavailableMessage = $derived.by(() => {
    if (view.status !== "unavailable") return "";
    switch (view.payload.reason) {
      case "ffmpeg_missing":
        return $t("videoFfmpegMissing");
      case "source_too_large":
        return $t("videoSourceTooLarge");
      case "source_unavailable":
        return $t("videoSourceUnavailable");
      case "transcode_failed":
        return $t("videoTranscodeFailed");
    }
  });
  /// AVIF/TIFF WebKit не умеет — их сначала перекодирует ffmpeg.
  const slowImage = $derived.by(() => {
    if (view.status !== "loading" || view.entry.isDir) return null;
    const ext = view.entry.ext;
    if (ext !== "avif" && ext !== "tif" && ext !== "tiff") return null;
    return { ext: ext.toUpperCase(), name: view.entry.name };
  });

  $effect(() => {
    const payload = mediaPayload;
    if (payload?.video) {
      if (payload.url !== mediaSrc && MAC_WEBVIEW) {
        // Новый элемент <video>: WKWebView не переживает повторный
        // load() того же элемента без потери масштаба слоя.
        mediaEpoch += 1;
      }
      mediaSrc = payload.url;
      mediaLoop = payload.loop === true;
    }
  });

  const entry = $derived(view.status === "closed" ? undefined : view.entry);
  const LOOP_MAX_SECONDS = 1.5;
  /// Сколько тиков progressTimer (400 мс) стартовый столл пайплайна ждёт
  /// перезагрузки. Обычная буферизация WebKitGTK на старте длится 0,5–1 с,
  /// поэтому порог заметно больше; затянувшийся столл (readyState=2,
  /// currentTime=0, paused=false) без перезагрузки остаётся мёртвым.
  const STARTUP_STALL_TICKS = 10;

  /// Перемотка видео стрелками ←/→ (±5 с, как в видеоплеерах). Обработчик
  /// в фазе захвата: срабатывает раньше глобального keydown списка файлов
  /// и гасит событие, чтобы стрелки не переключали файлы.
  const SEEK_SECONDS = 5;
  let seekHint = $state<string | null>(null);
  let seekHintTimer: ReturnType<typeof setTimeout> | null = null;

  function isModalOpen(): boolean {
    return document.querySelector(".modal-backdrop, .menu-backdrop") !== null;
  }

  function isTextInput(target: EventTarget | null): boolean {
    return (
      target instanceof HTMLElement &&
      target.closest("button, input, textarea, select, [contenteditable]") !== null
    );
  }

  function seekVideo(delta: number) {
    const element = mediaEl;
    if (!element || !Number.isFinite(element.duration)) return;
    element.currentTime = Math.min(
      Math.max(element.currentTime + delta, 0),
      element.duration,
    );
    seekHint = `${delta > 0 ? "+" : "−"}${SEEK_SECONDS} s`;
    if (seekHintTimer) clearTimeout(seekHintTimer);
    seekHintTimer = setTimeout(() => {
      seekHintTimer = null;
      seekHint = null;
    }, 700);
  }

  $effect(() => {
    if (!videoActive || !visible) return;

    const onSeekKey = (event: KeyboardEvent) => {
      // Delete и Cmd/Ctrl+Delete работают при открытой панели так же, как
      // Cmd+Delete на macOS: перехватываем в capture-фазе, потому что
      // медиа-контролы WebKit могут останавливать всплытие клавиш.
      if (
        event.code === "Delete" ||
        (event.code === "Backspace" && (event.metaKey || event.ctrlKey))
      ) {
        if (isModalOpen() || isTextInput(event.target)) return;
        event.preventDefault();
        event.stopPropagation();
        ondeletekey();
        return;
      }

      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
      if (isModalOpen() || isTextInput(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      seekVideo(event.key === "ArrowRight" ? SEEK_SECONDS : -SEEK_SECONDS);
    };
    window.addEventListener("keydown", onSeekKey, true);
    return () => window.removeEventListener("keydown", onSeekKey, true);
  });

  const fontUrl = $derived(
    view.status === "open" && view.payload.kind === "font" ? view.payload.url : null,
  );

  $effect(() => {
    const element = mediaEl;
    const url = mediaSrc;
    const active = videoActive;
    if (!element) return;

    if (!active) {
      // Гасим видео во всех состояниях, кроме перехода к следующему видео
      // (loading + постер уже готов): confirm/error/текст/картинка/закрыто.
      // Без этого кадр и звук старого видео «залипали» поверх confirm.
      if (!showMedia) {
        // Звук выключаем сразу, а паузу откладываем до отрисовки нового
        // файла: pause() играющего видео может заморозить кадр на 1–2 с.
        element.muted = true;
        scheduleStop(element);
        starting = false;
      }
      return;
    }

    cancelScheduledStop();

    if (!url) return;

    // Тот же файл и тот же элемент — просто продолжаем играть.
    if (loadedUrl === url && loadedElement === element) {
      starting = false;
      element.muted = MAC_WEBVIEW ? false : autoplayVideo;
      if (autoplayVideo && element.paused) {
        const p = element.play();
        if (p) p.catch(() => {});
      }
      return;
    }

    // Новый файл: 1) полностью останавливаем и освобождаем старый
    // пайплайн, 2) ждём 300 мс, 3) загружаем и запускаем новый.
    // Для первого источника старого пайплайна нет — не тратим эти 300 мс.
    if (reloadUrl !== url) {
      reloadUrl = url;
      reloadAttempts = 0;
      reloadFailed = false;
    }
    const firstSource = loadedUrl === null;
    let cancelled = false;
    loadedUrl = url;
    loadedElement = element;
    starting = true;
    if (starterTimer) clearTimeout(starterTimer);
    // Страховка: не держим постер поверх контролов, если играть так и не начали.
    starterTimer = setTimeout(() => {
      starterTimer = null;
      starting = false;
    }, 3000);

    if (!firstSource) {
      element.muted = true;
      element.pause();
      element.removeAttribute("src");
      element.load(); // это полностью освобождает GStreamer-пайплайн
    }

    let attempts = reloadAttempts;
    let mediaFailed = reloadFailed;
    const recordAttempt = () => {
      attempts += 1;
      reloadAttempts = attempts;
    };
    let watchdog: ReturnType<typeof setTimeout> | null = null;
    /// Зацикленный клип может «зависнуть» на границе: playing, но время
    /// не растёт. Перезагружаем источник — loop сохраняется.
    let lastTime = -1;
    let frozenChecks = 0;
    let startupStallTicks = 0;
    /// Замороженный на нуле currentTime на старте — это не зависшая
    /// граница цикла, а буферизация WebKit: при `loop=false` пайплайн
    /// встаёт «на паузу буферизации», не ставя паузу самому элементу, и
    /// время не идёт ~0,5–1 с. Перезагрузка в этот момент роняет
    /// начавшееся воспроизведение («3 перезапуска при открытии»).
    /// Поэтому остановку после первого продвижения времени считаем
    /// зависанием сразу, а затянувшийся столл на старте — только после
    /// STARTUP_STALL_TICKS тиков (см. `startupStallTicks`).
    let playbackAdvanced = false;
    /// Настоящая политика зацикливания (≤1,5 с — loop, иначе — один
    /// проигрыш). На WebKitGTK её нельзя применять до старта: при
    /// `loop=false` в момент play() WebKit делает FLUSHING-сик и его
    /// on-disk buffering (сломан, gstreamer #3129 — WebKit сам отключает
    /// его только для loop) сбрасывает процент до 1% и роняет пайплайн в
    /// «Pausing stream for buffering» без возобновления. Поэтому на Linux
    /// стартуем с loop=true (segment-сик без сброса буфера — как в старых
    /// версиях), а политику применяем, когда время пошло.
    let loopPolicyApplied = !LINUX_WEBKIT;
    /// Настоящая политика зацикливания — та же, что в tryPlay.
    const policyLoop = () =>
      mediaLoop ||
      (Number.isFinite(element.duration) &&
        element.duration > 0 &&
        element.duration <= LOOP_MAX_SECONDS);
    const progressTimer = setInterval(() => {
      if (cancelled || mediaFailed || element.error) return;
      const time = element.currentTime;
      if (!element.paused && !element.ended) {
        if (time > 0.05) {
          if (!playbackAdvanced) {
            void debugLog(
              `video advanced t=${time.toFixed(2)} ready=${element.readyState} attempts=${attempts}`,
            );
          }
          playbackAdvanced = true;
          if (!loopPolicyApplied) {
            loopPolicyApplied = true;
            element.loop = policyLoop();
          }
        }
        if (!playbackAdvanced) {
          startupStallTicks = time < 0.05 ? startupStallTicks + 1 : 0;
          if (startupStallTicks >= STARTUP_STALL_TICKS) {
            if (attempts < 3) {
              recordAttempt();
              void debugLog(`startup stalled, reload #${attempts} url=${url}`);
              reloadSource();
            } else if (startupStallTicks === STARTUP_STALL_TICKS) {
              void debugLog(`startup stalled, giving up url=${url}`);
            }
          }
          lastTime = time;
          return;
        }
        frozenChecks = Math.abs(time - lastTime) < 0.01 ? frozenChecks + 1 : 0;
        if (frozenChecks >= 2) {
          // WebKitGTK иногда не отдаёт ended у не-зацикленных роликов:
          // его спуриос-EOS guard затирает EOS, когда позиция чуть меньше
          // длительности (гонка с флагом EOS у sink), время упирается в
          // конец и стоит. Такой стоп — не зависание, а завершение:
          // ставим паузу на последнем кадре вместо перезагрузки с начала
          // (иначе ролик зациклично перезапускается до исчерпания
          // попыток). Для зацикленных роликов стоп у конца — это граница
          // цикла, их по-прежнему лечит перезагрузка.
          const nearEnd =
            !element.loop &&
            Number.isFinite(element.duration) &&
            element.duration > 0 &&
            element.duration - time <= 0.5;
          if (nearEnd) {
            void debugLog(`stalled near end, finishing t=${time.toFixed(2)}`);
            element.pause();
            frozenChecks = 0;
            lastTime = time;
            return;
          }
          if (attempts < 3) {
            recordAttempt();
            void debugLog(`loop stalled, reload #${attempts} url=${url}`);
            reloadSource();
            return;
          }
        }
      } else {
        frozenChecks = 0;
        startupStallTicks = 0;
      }
      lastTime = time;
    }, 400);

    // НЕ вызываем play() синхронно: ранний play() на неготовом пайплайне
    // (особенно для webm-прокси по HTTP) «съедает» автоплей и оставляет
    // видео на паузе. Ждём готовности и пробуем play() по нескольким
    // событиям, а не единожды.
    const tryPlay = () => {
      if (cancelled || mediaFailed || element.error) return;
      // Зацикливание задаёт бэкенд: ролики не длиннее 1,5 с помечаются
      // как зацикленные. Если подсказки нет (старый ответ), применяем тот
      // же порог по длительности. На Linux до первого продвижения времени
      // держим loop=true — иначе WebKitGTK проваливается в паузу
      // буферизации на старте (см. комментарий у loopPolicyApplied).
      element.loop = loopPolicyApplied ? policyLoop() : true;
      if (!autoplayVideo) return;
      // Linux/GStreamer: беззвучный автоплей иначе не стартует.
      // macOS WKWebView и WebView2 играют со звуком в контексте действия
      // пользователя (Space/клик) — пробуем сразу с ним, при отказе
      // откатываемся на mute.
      element.muted = !MAC_WEBVIEW;
      const p = element.play();
      if (p) {
        p.catch(() => {
          if (!MAC_WEBVIEW) return;
          element.muted = true;
          const retry = element.play();
          if (retry) retry.catch(() => {});
        });
      }
    };

    // Самопроизвольная пауза в начале (смена webm при автоплее) —
    // подхватываем и пробуем снова, не пересоздавая источник.
    const revive = () => {
      if (cancelled || !autoplayVideo || mediaFailed || element.error) return;
      if (element.paused && element.currentTime < 0.05) {
        void debugLog(`stalled pipeline, retry play url=${url}`);
        tryPlay();
      }
    };

    /// Перезагрузка текущего источника с cache-busting `?r=N`: общая для
    /// зависшей границы цикла, стартового столла и ошибок media-элемента.
    const reloadSource = () => {
      if (cancelled || mediaFailed) return;
      if (MAC_WEBVIEW) {
        // Повторный load() того же элемента на WKWebView может
        // оставить слой видео в неправильном размере — пересоздаём.
        mediaEpoch += 1;
      } else {
        if (LINUX_WEBKIT) {
          // Перезагрузка идёт мимо startPipeline: сбрасываем применение
          // политики и выставляем loop=true до load(), чтобы WebKitGTK
          // создал пайплайн без сломанного on-disk buffering (gstreamer #3129).
          loopPolicyApplied = false;
          element.loop = true;
        }
        element.src = `${url}${url.includes("?") ? "&" : "?"}r=${attempts}`;
        element.load();
      }
      playbackAdvanced = false;
      lastTime = -1;
      frozenChecks = 0;
      startupStallTicks = 0;
      armWatchdog();
    };

    /// HTMLMediaElement error (например, MEDIA_ERR_SRC_NOT_SUPPORTED после
    /// исчерпания EGL-контекстов WebKitGTK) нельзя оставлять без реакции:
    /// без обработчика элемент молча остаётся неработоспособным. Логируем
    /// причину и до трёх раз перезагружаем источник с cache-busting `r=N`.
    const onError = () => {
      if (cancelled || mediaFailed) return;
      const mediaError = element.error;
      const code = mediaError?.code ?? 0;
      const message = mediaError?.message ?? "";
      void debugLog(
        `video error code=${code} message=${message} ready=${element.readyState} url=${url}`,
      );
      if (attempts < 3) {
        recordAttempt();
        reloadSource();
      } else {
        mediaFailed = true;
        reloadFailed = true;
        starting = false;
        void debugLog(`video error, giving up url=${url}`);
      }
    };

    // Страховка: если ни одно событие готовности не пришло, а часы
    // стоят — пробуем play() повторно, не перезагружая src (перезагрузка
    // сбрасывает прогресс и снова провоцирует ту же гонку).
    const armWatchdog = () => {
      if (watchdog) clearTimeout(watchdog);
      watchdog = setTimeout(() => {
        watchdog = null;
        if (cancelled || mediaFailed || element.error) return;
        if (element.paused && element.currentTime < 0.05 && element.readyState < 3) {
          recordAttempt();
          if (attempts >= 3) return;
          void debugLog(`stalled pipeline, retry #${attempts} url=${url}`);
          tryPlay();
        }
      }, 2500);
    };

    const startPipeline = (source: string) => {
      if (LINUX_WEBKIT) {
        // loop=true обязан стоять до load(): на WebKitGTK при loop=false
        // в момент создания пайплайна включается сломанный on-disk
        // buffering (gstreamer #3129). После предыдущего ролика loop уже
        // сброшен политикой, поэтому выставляем явно до src/load; иначе
        // примерно каждый второй ролик зависает на readyState=2/time≈0.
        loopPolicyApplied = false;
        element.loop = true;
      }
      element.muted = MAC_WEBVIEW ? false : autoplayVideo;
      element.src = source;
      element.load();

      element.addEventListener("canplay", tryPlay);
      element.addEventListener("loadeddata", tryPlay);
      element.addEventListener("loadedmetadata", tryPlay);
      element.addEventListener("pause", revive);
      element.addEventListener("error", onError);

      armWatchdog();
    };

    const releaseTimer = setTimeout(
      () => {
        if (cancelled) return;
        startPipeline(url);
      },
      firstSource ? 0 : 300,
    );

    return () => {
      cancelled = true;
      clearInterval(progressTimer);
      clearTimeout(releaseTimer);
      if (watchdog) clearTimeout(watchdog);
      if (starterTimer) clearTimeout(starterTimer);
      if (seekHintTimer) clearTimeout(seekHintTimer);
      cancelScheduledStop();
      // Снимаем обработчики, чтобы не копились между сменами файлов.
      element.removeEventListener("canplay", tryPlay);
      element.removeEventListener("loadeddata", tryPlay);
      element.removeEventListener("loadedmetadata", tryPlay);
      element.removeEventListener("pause", revive);
      element.removeEventListener("error", onError);
    };
  });

  // Первый настоящий кадр — убираем подложку со спиннером.
  $effect(() => {
    const element = mediaEl;
    if (!element) return;
    const onPlaying = () => {
      starting = false;
      void debugLog(
        `video playing t=${element.currentTime.toFixed(2)} muted=${element.muted} ready=${element.readyState}`,
      );
    };
    const onSeeked = () => {
      void debugLog(`video seeked t=${element.currentTime.toFixed(2)}`);
    };
    const onPause = () =>
      void debugLog(
        `video pause t=${element.currentTime.toFixed(2)} ended=${element.ended}`,
      );

    element.addEventListener("playing", onPlaying);
    element.addEventListener("pause", onPause);
    element.addEventListener("seeked", onSeeked);
    return () => {
      element.removeEventListener("playing", onPlaying);
      element.removeEventListener("pause", onPause);
      element.removeEventListener("seeked", onSeeked);
    };
  });

  $effect(() => {
    const url = fontUrl;
    if (!url) return;

    // JSON.stringify даёт корректно экранированную строку в двойных кавычках:
    // путь к шрифту (имя файла из каталога пользователя) не может оборвать
    // `src:url("…")` и не внедрит лишние токены в CSS.
    const style = document.createElement("style");
    style.textContent = `@font-face{font-family:"fastview-preview";src:url(${JSON.stringify(url)});}`;
    document.head.appendChild(style);
    return () => style.remove();
  });

  function action(event: MouseEvent, run: () => void) {
    (event.currentTarget as HTMLElement).blur();
    run();
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section
  class="preview"
  class:hidden={!visible}
  aria-label={entry?.name ?? ""}
>
  <header>
    <span class="name">{entry?.name ?? "—"}</span>
    {#if entry && !entry.isDir}
      <span class="meta">{formatSize(entry.size)}</span>
    {/if}
  </header>

  <div class="body" bind:this={bodyEl}>
    <div class="media-holder" class:hidden={!showMedia}>
      <div class="media-frame">
      {#key mediaEpoch}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video
          class="media-video"
          bind:this={mediaEl}
          controls
          preload="auto"
          muted={MAC_WEBVIEW ? false : autoplayVideo}
          playsinline
        ></video>
      {/key}
      {#if seekHint}
        <div class="seek-hint" aria-hidden="true">{seekHint}</div>
      {/if}
        {#if preparing && (poster || videoActive)}
          <div class="media-overlay">
            {#if poster}
              <img class="media-poster" src={poster} alt="" />
            {/if}
            <div class="media-loading">
              <span class="spinner" aria-hidden="true"></span>
              <span class="media-loading-label">{$t("decoding")}</span>
            </div>
          </div>
        {/if}
      </div>
    </div>

    {#if slowImage}
      <div class="decode-wait">
        <span class="spinner" aria-hidden="true"></span>
        <p>{$t("decoding")}</p>
        <p class="meta">{slowImage.ext} · {slowImage.name}</p>
      </div>
    {:else if view.status === "loading" && !poster}
      <p class="muted">{$t("loading")}</p>
    {:else if view.status === "error"}
      <p class="error">{view.message}</p>
    {:else if view.status === "unavailable"}
      <div class="confirm unavailable">
        <p class="error">{mediaUnavailableMessage}</p>
        <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
        <div class="actions">
          <button
            type="button"
            class="primary"
            onclick={(event) => action(event, () => onopen(view.entry, false))}
          >
            {$t("openExternal")}
          </button>
        </div>
      </div>
    {:else if view.status === "confirm"}
      <div class="confirm">
        <p><strong>{view.entry.name}</strong> — {$t("binary")}.</p>
        <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
        <div class="actions">
          <button
            type="button"
            class="primary"
            onclick={(event) => action(event, () => onopen(view.entry, remember))}
          >
            {$t("openExternal")}
          </button>
          <button
            type="button"
            onclick={(event) => action(event, () => onhex(view.entry, remember))}
          >
            Hex
          </button>
          <button type="button" onclick={(event) => action(event, onclose)}>
            {$t("cancel")}
          </button>
        </div>
        <label class="remember">
          <input type="checkbox" bind:checked={remember} />
          {$t("remember")}
        </label>
      </div>
    {:else if view.status === "open" && view.payload.kind === "text"}
      <pre>{view.payload.text}{view.payload.truncated ? "\n\n" + $t("truncated") : ""}</pre>
      {#if view.payload.note === "extracted-text"}
        <p class="meta note">{$t("textExtracted")}</p>
      {/if}
      <p class="meta">{view.payload.mime} · {view.payload.encoding}</p>
    {:else if view.status === "open" && view.payload.kind === "image"}
      <img src={view.payload.url} alt={view.entry.name} />
    {:else if view.status === "open" && view.payload.kind === "hex"}
      <pre class="hex"
        >{view.payload.lines}{view.payload.truncated
          ? "\n" + $t("hexTruncated", { bytes: view.payload.bytesRead, size: view.payload.size })
          : ""}</pre
      >
      <p class="meta">{view.payload.mime} · {$t("hexDump")}</p>
    {:else if view.status === "open" && view.payload.kind === "table"}
      {#if view.payload.sheet}
        <p class="meta">{$t("sheet")}: {view.payload.sheet}</p>
      {/if}
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              {#each view.payload.columns as column}
                <th>{column}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each view.payload.rows as row}
              <tr>
                {#each row as cell}
                  <td>{cell}</td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <p class="meta">
        {view.payload.mime} · {formatSize(view.payload.size)}{view.payload.truncated
          ? " · " + $t("tableTruncated")
          : ""}
      </p>
    {:else if view.status === "open" && view.payload.kind === "archive"}
      <ul class="archive">
        {#each view.payload.entries as item}
          <li class:dir={item.isDir}>
            <span class="arc-name">{item.name}</span>
            <span class="meta">{item.isDir ? "" : formatSize(item.size)}</span>
          </li>
        {/each}
      </ul>
      <p class="meta">
        {view.payload.format} · {$t("entries", { count: view.payload.total })}{view.payload
          .truncated
          ? " · " + $t("archiveTruncated")
          : ""}
      </p>
      {#if isExtractable(view.entry) || isUnity(view.entry)}
        <div class="actions extract-row">
          {#if isUnity(view.entry)}
            <button
              type="button"
              class="primary"
              onclick={(event) => action(event, () => onunpackunity(view.entry))}
            >
              {$t("unpackUnity")}
            </button>
          {:else}
            <button
              type="button"
              class="primary"
              onclick={(event) => action(event, () => onextract(view.entry))}
            >
              {$t("extract")}
            </button>
          {/if}
        </div>
      {/if}
    {:else if view.status === "open" && view.payload.kind === "pdf"}
      <PdfView url={view.payload.url} size={view.payload.size} />
    {:else if view.status === "open" && view.payload.kind === "html"}
      <iframe
        class="html-frame"
        sandbox=""
        src={view.payload.url}
        title={`HTML: ${view.entry.name}`}
      ></iframe>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)} · sandbox</p>
    {:else if view.status === "open" && view.payload.kind === "media"}
      {#if !view.payload.video}
        <audio class="media-audio" src={view.payload.url} controls preload="metadata"></audio>
      {/if}
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {:else if view.status === "open" && view.payload.kind === "font"}
      <div class="font-sample">
        <p class="font-line" style="font-size: 32px">
          Съешь ещё этих мягких французских булок, да выпей чаю
        </p>
        <p class="font-line" style="font-size: 24px">ABCDEFGHIJKLMNOPQRSTUVWXYZ</p>
        <p class="font-line" style="font-size: 24px">abcdefghijklmnopqrstuvwxyz 0123456789</p>
        <p class="font-line" style="font-size: 18px">
          !@#$%^&amp;*()_+-=[]&#123;&#125;;:'",.&lt;&gt;/?\|`~
        </p>
      </div>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {:else if view.status === "open" && view.payload.kind === "unsupported"}
      <p class="muted">{view.payload.reason}</p>
      <p class="meta">{view.payload.mime} · {formatSize(view.payload.size)}</p>
    {/if}
  </div>

  <footer>{$t("footer")}</footer>
</section>
