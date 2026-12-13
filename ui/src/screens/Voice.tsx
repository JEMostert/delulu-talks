import { useCallback, useEffect, useRef, useState } from "react";
import * as ipc from "../ipc";
import {
  IconButton,
  Line,
  Segmented,
  Select,
  Tag,
  tipId,
} from "../components/Controls";
import { Icon } from "../components/Icon";
import { speakCommand } from "../helpers";
import { errorText, type AppState } from "../state";

const samples = {
  en: "The build finished. All the tests passed, and your changes are ready to review.",
  nl: "De build is klaar. Alle tests zijn geslaagd en je kunt de wijzigingen bekijken.",
};
const limit = 400;
type Playback = "idle" | "preparing" | "playing";
let lastRequest = 0;

/** Cancel synthesis and playback independently. A late WAV or play rejection
 * belongs to its original request, even after leaving and reopening Voice. */
export class VoicePlayer {
  private current?: { id: number; audio?: HTMLAudioElement };
  private speed = 1;
  private volume = 0.8;

  constructor(private update: (phase: Playback, error?: string) => void) {}

  adjust(speed: number, volume: number) {
    this.speed = speed;
    this.volume = volume;
    if (this.current?.audio) {
      this.current.audio.playbackRate = speed;
      this.current.audio.volume = volume;
    }
  }

  stop() {
    this.finish();
  }

  private finish(error?: string) {
    const current = this.current;
    this.current = undefined;
    if (current?.audio) {
      const { audio } = current;
      audio.onended = audio.onerror = null;
      audio.pause();
      URL.revokeObjectURL(audio.src);
      audio.removeAttribute("src");
      audio.load();
    } else if (current && !error) {
      void ipc.stopVoicePreview(current.id).catch((e) => {
        if (!this.current) this.update("idle", errorText(e));
      });
    }
    this.update("idle", error);
  }

  async play(sample: ipc.VoiceSample) {
    if (this.current) this.stop();
    lastRequest = Math.max(Date.now(), lastRequest + 1);
    const id = lastRequest;
    this.current = { id };
    this.update("preparing");
    const fail = (message: string) => {
      if (this.current?.id !== id) return;
      this.finish(message);
    };
    try {
      const wav = await ipc.previewVoice(id, sample);
      if (this.current?.id !== id) return;
      const audio = new Audio();
      this.current.audio = audio;
      audio.onended = () => {
        if (this.current?.id === id) this.stop();
      };
      audio.onerror = () =>
        fail("Could not play this sample. Check your audio output.");
      audio.src = URL.createObjectURL(new Blob([wav], { type: "audio/wav" }));
      audio.defaultPlaybackRate = this.speed;
      this.adjust(this.speed, this.volume);
      await audio.play();
      if (this.current?.id === id) this.update("playing");
    } catch (e) {
      fail(
        this.current?.audio
          ? "Could not play this sample. Check your audio output."
          : errorText(e),
      );
    }
  }
}

/** "F1" → "Female 1", "M3" → "Male 3". */
export function voiceLabel(voice: string) {
  const kind = voice.startsWith("F") ? "Female" : "Male";
  return `${kind} ${voice.slice(1)}`;
}

export function Voice({ state }: { state: AppState }) {
  const { navigate, setNotice, copy } = state;
  const [status, setStatus] = useState<ipc.VoiceStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [lang, setLang] = useState<ipc.VoiceSample["lang"]>("en");
  const [drafts, setDrafts] = useState(samples);
  const text = drafts[lang];
  const [speed, setSpeed] = useState(1);
  const [volume, setVolume] = useState(0.8);
  const [phase, setPhase] = useState<Playback>("idle");
  const [playError, setPlayError] = useState<string>();
  const [player] = useState(
    () =>
      new VoicePlayer((phase, reason) => {
        setPhase(phase);
        setPlayError(reason);
      }),
  );
  useEffect(() => {
    const stop = () => player.stop();
    const hidden = () => {
      if (document.hidden) stop();
    };
    document.addEventListener("visibilitychange", hidden);
    const unlisten = ipc
      .onVoiceHidden(stop)
      .catch((e) => setNotice(errorText(e)));
    return () => {
      document.removeEventListener("visibilitychange", hidden);
      void unlisten.then((off) => off?.());
      stop();
    };
  }, [player, setNotice]);
  useEffect(() => player.adjust(speed, volume), [player, speed, volume]);

  const check = useRef(0);
  const refresh = useCallback(async () => {
    const request = ++check.current;
    try {
      const next = await ipc.getVoiceStatus();
      if (request !== check.current) return;
      setStatus(next);
      setError(null);
    } catch (e) {
      if (request !== check.current) return;
      setStatus(null);
      setError(errorText(e));
    }
  }, []);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  // The model or engine may have disappeared since the last status check.
  useEffect(() => {
    if (playError) void refresh();
  }, [playError, refresh]);
  useEffect(() => {
    if (!status?.installing) return;
    const timer = setInterval(() => void refresh(), 2000);
    return () => clearInterval(timer);
  }, [status?.installing, refresh]);

  const choose = async (voice: string) => {
    player.stop();
    setSaving(true);
    try {
      await ipc.setVoice("agent", voice);
      await refresh();
    } catch (e) {
      setNotice(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  function edit(value: string) {
    player.stop();
    setDrafts({ ...drafts, [lang]: value });
  }

  const command = speakCommand(text, ipc.isMac ? status?.cliPath : undefined);
  const ready = Boolean(
    status?.ready && status.model && status.engine && !status.installing,
  );
  const busy = phase !== "idle";
  const valid =
    text.trim().length > 0 && text.length <= limit && !text.includes("\0");
  function previewHint() {
    if (error) return error;
    if (!status) return "Checking voice…";
    if (status.installing) return "Installing the voice model…";
    if (!status.model) return "Install the voice model in Models to listen.";
    if (!status.engine) return "Voice engine missing. Reinstall Delulu Talks.";
    if (!ready) return "Voice unavailable. Check your delulu installation.";
    if (saving) return "Saving voice…";
    if (!valid) return "Enter some text to listen.";
    if (phase === "preparing") return "Preparing audio…";
    if (phase === "playing") return `Playing · ${voiceLabel(status.voice)}`;
    return playError ?? "AI-generated voice";
  }
  const hint = previewHint();

  return (
    <div className="screen">
      <header className="screen-head">
        <h1>Voice</h1>
        <VoiceTag
          status={status}
          error={error}
          onRetry={() => void refresh()}
          onModels={() => navigate("Models")}
        />
      </header>
      <div className="cards">
        <section className="glass-card" aria-labelledby="voice-agent">
          <h2 id="voice-agent" className="card-label">
            Agent voice
          </h2>
          <Line
            label="Spoken replies"
            tip="Agents speak short replies aloud with delulu speak, in Dutch or English, on this computer"
          >
            {ready ? (
              <Tag tone="ok">On</Tag>
            ) : (
              <Tag tone="plain" tip={hint}>
                Off
              </Tag>
            )}
          </Line>
          <Line label="Voice" htmlFor="agent-voice" tip="An AI-generated voice">
            <Select
              id="agent-voice"
              value={status?.voice ?? ""}
              disabled={!status?.model || status.installing || saving}
              describedBy={tipId("agent-voice")}
              onChange={choose}
            >
              {(status?.voices ?? []).map((v) => (
                <option key={v} value={v}>
                  {voiceLabel(v)}
                </option>
              ))}
            </Select>
          </Line>
          <Line label="Model">
            <span className="line-value">{status?.modelLabel ?? "…"}</span>
            <IconButton
              icon="box"
              label="Open Models"
              onClick={() => navigate("Models")}
            />
          </Line>
          <div className="voice-cli">
            <h3 className="card-label">Terminal command</h3>
            <div
              className="try-command"
              data-tip="Run in a terminal with the saved agent voice"
            >
              <code>{command}</code>
              <IconButton
                icon="copy"
                label="Copy command"
                size={15}
                disabled={!valid || saving}
                onClick={() => void copy(command)}
              />
            </div>
          </div>
        </section>
        <section className="glass-card" aria-labelledby="voice-try">
          <div className="try">
            <div className="voice-toolbar">
              <h2 id="voice-try" className="card-label">
                Voice preview
              </h2>
              <Segmented
                name="voice-language"
                label="Sample language"
                value={lang}
                options={[
                  { value: "en", label: "English" },
                  { value: "nl", label: "Dutch" },
                ]}
                onChange={(value) => {
                  player.stop();
                  setLang(value);
                }}
              />
            </div>
            <label className="visually-hidden" htmlFor="voice-text">
              Text to speak
            </label>
            <textarea
              id="voice-text"
              className="try-text"
              rows={3}
              lang={lang}
              spellCheck={false}
              value={text}
              maxLength={limit}
              aria-describedby="voice-count"
              placeholder={
                lang === "en" ? "Type your own sample…" : "Typ je eigen tekst…"
              }
              onChange={(e) => edit(e.target.value)}
            />
            <div className="voice-toolbar">
              <button
                type="button"
                className="button quiet small"
                disabled={text === samples[lang]}
                onClick={() => edit(samples[lang])}
              >
                Reset sample
              </button>
              <span className="voice-count" id="voice-count">
                {text.length} / {limit}
              </span>
            </div>
            <div className="voice-mix">
              <label>
                Preview speed
                <span>{speed.toFixed(2)}×</span>
                <input
                  type="range"
                  min="0.75"
                  max="1.5"
                  step="0.05"
                  value={speed}
                  aria-label="Preview speed"
                  aria-valuetext={`${speed} times`}
                  onChange={(e) => setSpeed(e.target.valueAsNumber)}
                />
              </label>
              <label>
                Volume
                <span>{Math.round(volume * 100)}%</span>
                <input
                  type="range"
                  min="0"
                  max="1"
                  step="0.01"
                  value={volume}
                  aria-label="Preview volume"
                  aria-valuetext={`${Math.round(volume * 100)}%`}
                  onChange={(e) => setVolume(e.target.valueAsNumber)}
                />
              </label>
            </div>
            <div className="voice-footer">
              <p
                className={
                  playError || error ? "voice-hint error" : "voice-hint"
                }
                id="voice-hint"
                role="status"
              >
                {hint}
              </p>
              <button
                type="button"
                className="button primary"
                aria-describedby="voice-hint"
                disabled={!busy && (!ready || !valid || saving)}
                onClick={() => {
                  if (busy) player.stop();
                  else if (status)
                    void player.play({ text, voice: status.voice, lang });
                }}
              >
                {busy ? (
                  <span className="voice-stop" aria-hidden="true" />
                ) : (
                  <Icon name="play" size={16} />
                )}
                {busy ? "Stop" : "Play sample"}
              </button>
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}

/** The voice model's state; when it is missing, a way to the Models page. */
function VoiceTag({
  status,
  error,
  onRetry,
  onModels,
}: {
  status: ipc.VoiceStatus | null;
  error: string | null;
  onRetry: () => void;
  onModels: () => void;
}) {
  if (!status && error)
    return (
      <>
        <Tag tone="warn" tip={error}>
          Unavailable
        </Tag>
        <IconButton icon="history" label="Check again" onClick={onRetry} />
      </>
    );
  if (!status) return <Tag tone="plain">Checking</Tag>;
  if (status.installing) return <Tag>Installing</Tag>;
  if (!status.model)
    return (
      <button
        type="button"
        className="tag warn tag-button"
        data-tip={`Install ${status.modelLabel} on the Models page`}
        onClick={onModels}
      >
        Voice model missing
        <Icon name="chevron" size={12} />
      </button>
    );
  if (!status.engine)
    return (
      <Tag
        tone="warn"
        tip="The voice engine is missing. Reinstall Delulu Talks."
      >
        Engine missing
      </Tag>
    );
  if (!status.ready) return <Tag tone="warn">Unavailable</Tag>;
  return (
    <Tag tone="ok" tip={`Voice model: ${status.modelLabel}`}>
      Ready
    </Tag>
  );
}
