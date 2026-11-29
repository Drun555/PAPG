import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import Marketplace, { ArchiveDialog, hasUpdate, useMarketplace } from "./clockfaces.jsx";
import { Button } from "@/components/ui/pixelact-ui/button";
import { Input } from "@/components/ui/pixelact-ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/pixelact-ui/select";

async function api(path, body) {
  const response = await fetch(
    "/api/" + path,
    body
      ? {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        }
      : {},
  );
  const value = await response.json();
  if (!response.ok) throw Error(value.error);
  return value;
}
function Picker({ label, value, options, onChange, names, container }) {
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger aria-label={label}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent
        container={container}
        className={container === undefined ? "sidebar-options" : undefined}
      >
        {options.map((v) => (
          <SelectItem key={v} value={v}>
            {names?.get(v) || v}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
function Monitor({ screen, error }) {
  const ref = useRef(null),
    ambient = useRef(null),
    [w, h] = screen.size;
  useEffect(() => {
    const ctx = ref.current.getContext("2d");
    ctx.clearRect(0, 0, w, h);
    const light = ambient.current.getContext("2d");
    light.clearRect(0, 0, w, h);
    if (!screen.on || !screen.frame) return;
    const im = ctx.createImageData(w, h),
      rgb = atob(screen.frame);
    for (let i = 0, j = 0; i < rgb.length; i += 3, j += 4) {
      for (let k = 0; k < 3; k++) im.data[j + k] = rgb.charCodeAt(i + k);
      im.data[j + 3] = 255;
    }
    ctx.putImageData(im, 0, 0);
    light.drawImage(ref.current, 0, 0);
  }, [w, h, screen.on, screen.frame]);
  return (
    <figure>
      {error && (
        <p role="alert" className="preview-error">
          {error}
        </p>
      )}
      <div className="screen-stage">
        <div className="ambient-halo" aria-hidden="true">
          <canvas className="ambient" ref={ambient} width={w} height={h} />
        </div>
        <div
          className="monitor"
          style={{ "--x": 100 / w + "%", "--y": 100 / h + "%" }}
        >
          <canvas
            ref={ref}
            width={w}
            height={h}
            aria-label="Clockface preview"
          />
        </div>
      </div>
    </figure>
  );
}
function Tile({ name, version, active, onClick, onUpdate }) {
  const [png, set] = useState(null);
  const title = name.slice(0, -4);
  useEffect(() => {
    let live = true;
    api("thumbnail", { name })
      .then((v) => {
        if (live) set(v);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [name, version]);
  return (
    <div className="face-tile">
      <Button aria-pressed={active} onClick={onClick}>
        <span className="face-thumbnail">
          {png && <img alt="" src={"data:image/png;base64," + png} />}
        </span>
        {title}
      </Button>
      {onUpdate && (
        <button type="button" className="update-badge" aria-label={`Update ${title}`} onClick={onUpdate}>
          Update
        </button>
      )}
    </div>
  );
}
function FaceControls({ screen, act, adding }) {
  const actions = useRef(null);
  actions.current = { act, controls: screen.controls, adding };
  const [held, setHeld] = useState(new Map());
  useEffect(() => {
    const down = (e) => {
      if (
        e.repeat ||
        e.isComposing ||
        e.altKey ||
        e.ctrlKey ||
        e.metaKey ||
        actions.current.adding ||
        e.defaultPrevented ||
        e.target.closest?.(
          "input,textarea,select,[contenteditable=true],[role=listbox],[role=option],[role=combobox][aria-expanded=true]",
        )
      )
        return;
      const key = e.key === " " ? "Space" : e.key;
      if (["Space", "Enter"].includes(key) && e.target.closest?.("button,a"))
        return;
      const c = actions.current.controls.find(
        (c) =>
          c.type === "button" && c.key?.toLowerCase() === key.toLowerCase(),
      );
      if (!c) return;
      e.preventDefault();
      setHeld((prev) => new Map(prev).set(e.code || e.key, c.id));
      actions.current.act("input", { id: c.id });
    };
    const up = (e) =>
      setHeld((prev) => {
        const next = new Map(prev);
        next.delete(e.code || e.key);
        return next;
      });
    const clear = () => setHeld(new Map());
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    window.addEventListener("blur", clear);
    document.addEventListener("visibilitychange", clear);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
      window.removeEventListener("blur", clear);
      document.removeEventListener("visibilitychange", clear);
    };
  }, []);
  const render = (c) => {
    const submit = (value) => act("input", { id: c.id, value });
    if (c.type === "button")
      return (
        <Button
          key={c.id}
          aria-keyshortcuts={c.key}
          data-held={[...held.values()].includes(c.id)}
          onClick={() => submit()}
        >
          {c.label}
          {c.key && <kbd>{c.key}</kbd>}
        </Button>
      );
    if (c.type === "select")
      return (
        <div className="field" key={c.id}>
          {c.label}
          <Picker
            label={c.label}
            value={screen.inputs[c.id]}
            options={c.options}
            onChange={submit}
          />
        </div>
      );
    return (
      <label className="field" key={c.id}>
        {c.label}
        <Input
          type={c.type}
          defaultValue={c.type === "text" ? screen.inputs[c.id] : undefined}
          onBlur={(e) => {
            if (c.type === "text" && e.target.value !== screen.inputs[c.id])
              submit(e.target.value);
          }}
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (file) {
              const reader = new FileReader();
              reader.onload = () => submit(reader.result.split(",")[1]);
              reader.readAsDataURL(file);
            }
          }}
        />
      </label>
    );
  };
  return (
    <div className="controls pixel-font">
      {screen.controls.filter((c) => !c.isSetting).map(render)}
      {screen.controls.some((c) => c.isSetting) && (
        <details>
          <summary>Settings</summary>
          {screen.controls.filter((c) => c.isSetting).map(render)}
        </details>
      )}
    </div>
  );
}
function DeviceForm({ platforms, done, cancel }) {
  const [platform, set] = useState(platforms[0]);
  const [dialog, setDialog] = useState(null);
  const [error, fail] = useState("");
  useEffect(() => {
    if (!dialog) return;
    dialog.showModal();
    return () => dialog.close();
  }, [dialog]);
  return (
    <dialog
      ref={setDialog}
      className="device-dialog"
      aria-labelledby="add-title"
      onCancel={cancel}
    >
      <form
        className="device-form"
        onSubmit={async (e) => {
          e.preventDefault();
          const friendly_name =
            e.currentTarget.elements.friendly_name.value.trim();
          const ip = e.currentTarget.elements.ip.value.trim();
          try {
            await api("device", { ip, platform, friendly_name });
            done(ip);
          } catch (e) {
            fail(e.message);
          }
        }}
      >
        <h2 id="add-title">Add device</h2>
        <label className="field">
          Friendly name
          <Input name="friendly_name" placeholder="Desk display" autoFocus />
        </label>
        <label className="field">
          IP address
          <Input name="ip" required placeholder="192.168.1.64" />
        </label>
        <div className="field">
          Platform
          <Picker
            container={dialog}
            label="Platform"
            options={platforms}
            value={platform}
            onChange={set}
          />
        </div>
        {error && <p role="alert">{error}</p>}
        <div className="form-actions">
          <Button type="submit">Add device</Button>
          <Button type="button" onClick={cancel}>
            Cancel
          </Button>
        </div>
      </form>
    </dialog>
  );
}
function SettingsForm({ settings, close, onSave }) {
  const dialog = useRef(null);
  const [error, fail] = useState("");
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    const el = dialog.current;
    el.showModal();
    return () => el.close();
  }, []);
  async function save(event) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    setSaving(true);
    fail("");
    try {
      onSave(await api("settings", Object.fromEntries(fields)));
    } catch (error) {
      fail(error.message);
      setSaving(false);
    }
  }
  return (
    <dialog
      ref={dialog}
      className="device-dialog"
      aria-labelledby="settings-title"
      onCancel={(event) => {
        if (saving) event.preventDefault();
        else close();
      }}
    >
      <form className="device-form" onSubmit={save}>
        <h2 id="settings-title">Settings</h2>
        <label className="field">
          Home Assistant URL
          <Input
            name="url"
            type="url"
            required
            autoFocus
            defaultValue={settings.url}
            placeholder="http://homeassistant.local:8123"
          />
        </label>
        <label className="field">
          Access token
          <Input
            name="token"
            type="password"
            autoComplete="new-password"
            required={!settings.has_token}
            placeholder={
              settings.has_token
                ? "Keep saved token"
                : "Long-lived access token"
            }
          />
        </label>
        {error && <p role="alert">{error}</p>}
        <div className="form-actions">
          <Button type="submit" disabled={saving}>
            Save
          </Button>
          <Button type="button" disabled={saving} onClick={close}>
            Cancel
          </Button>
        </div>
      </form>
    </dialog>
  );
}
function DisplayControls({ value, commit, on, toggle }) {
  const [draft, setDraft] = useState(null),
    ref = useRef(null),
    handler = useRef(commit);
  handler.current = commit;
  useEffect(() => {
    const el = ref.current;
    let revision = 0;
    const change = async () => {
      const sequence = ++revision;
      await handler.current(+el.value);
      if (revision === sequence) setDraft(null);
    };
    el.addEventListener("change", change);
    return () => {
      revision++;
      el.removeEventListener("change", change);
    };
  }, []);
  return (
    <div
      className="display-controls"
      role="group"
      aria-label="Display controls"
    >
      <span aria-hidden="true" className="sun">
        ☀
      </span>
      <input
        ref={ref}
        aria-label="Brightness"
        type="range"
        min="0"
        max="100"
        value={draft ?? value}
        onChange={(e) => setDraft(+e.target.value)}
      />
      <output aria-hidden="true">{draft ?? value}%</output>
      <button
        type="button"
        role="switch"
        aria-label="Power"
        title="Power"
        aria-checked={on}
        onClick={toggle}
        className="power-switch"
      >
        <span />
      </button>
    </div>
  );
}
function App() {
  const [data, set] = useState(null),
    [error, fail] = useState(""),
    [connectionError, setConnectionError] = useState(""),
    [chosen, choose] = useState(localStorage.device || "Preview"),
    [display, select] = useState(0),
    [adding, open] = useState(false),
    [settingsOpen, showSettings] = useState(false),
    [marketplaceOpen, showMarketplace] = useState(location.hash === "#marketplace"),
    [selectedFace, selectFace] = useState(null);
  const marketplace = useMarketplace(marketplaceOpen);
  useEffect(() => {
    const navigate = () => showMarketplace(location.hash === "#marketplace");
    window.addEventListener("hashchange", navigate);
    return () => window.removeEventListener("hashchange", navigate);
  }, []);
  useEffect(() => {
    let live = true,
      timer;
    async function poll() {
      try {
        const v = await api("state");
        if (live) {
          set(v);
          setConnectionError("");
        }
      } catch (e) {
        if (live) setConnectionError(e.message);
      } finally {
        if (live) timer = setTimeout(poll, 250);
      }
    }
    poll();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, []);
  if (!data)
    return (
      <p className="preview-error" role={connectionError ? "alert" : "status"}>
        {connectionError || "Connecting…"}
      </p>
    );
  const device = data.displays[chosen] ? chosen : "Preview",
    screens = data.displays[device],
    index = screens[display] ? display : 0,
    s = screens[index];
  const versions = data.clockfaceVersions ?? {};
  const available = new Map(marketplace.faces?.map((face) => [face.name, face]));
  function pick(ip) {
    fail("");
    choose(ip);
    localStorage.device = ip;
    select(0);
  }
  async function act(op, extra) {
    try {
      await api("action", { device, display: index, op, ...extra });
      set(await api("state"));
      fail("");
    } catch (e) {
      fail(e.message);
    }
  }
  async function refreshClockfaces() {
    try {
      set(await api("state"));
    } catch (e) {
      setConnectionError(e.message);
    }
  }
  async function removeClockface(name) {
    const result = await api("clockfaces/delete", { name, version: versions[name] });
    await refreshClockfaces();
    return result.errors ?? [];
  }
  const displays = (
    <main>
      <aside className="sidebar" aria-label="Display and clockface controls">
        <section>
          <h2>Clockfaces</h2>
          <div className="faces">
            {data.clockfaces.map((name) => {
              const face = available.get(name);
              const version = versions[name];
              return (
                <Tile
                  key={name}
                  name={name}
                  version={version}
                  active={s.face === name}
                  onClick={() => act("face", { face: name })}
                  onUpdate={hasUpdate(version, face?.version) ? () => selectFace(face) : undefined}
                />
              );
            })}
          </div>
          {!data.clockfaces.length && "Add ZIP files to ./clockfaces/."}
        </section>

        <DisplayControls
          key={device + ":" + index}
          on={s.on}
          value={s.brightness}
          commit={(value) => act("brightness", { value })}
          toggle={() => act("power", { value: !s.on })}
        />
        <FaceControls
          key={JSON.stringify([device, index, s.face, versions[s.face]])}
          screen={s}
          act={act}
          adding={adding || settingsOpen || Boolean(selectedFace)}
        />
      </aside>
      <Monitor
        screen={s}
        error={
          connectionError ||
          error ||
          (!["Ready", "Connected"].includes(s.status) && s.status)
        }
      />
    </main>
  );
  return (
    <>
      <header className="app-header">
        <nav className="app-tabs" aria-label="PAPG">
          <a href="#clockfaces" aria-current={!marketplaceOpen ? "page" : undefined}>
            Clockfaces
          </a>
          <a href="#marketplace" aria-current={marketplaceOpen ? "page" : undefined}>
            Marketplace
          </a>
        </nav>
        <div className="header-controls" role="group" aria-label="Device controls">
          {data.devices.length > 0 && (
            <Picker
              label="Device"
              names={new Map(data.devices.map((d) => [d.ip, d.friendly_name]))}
              options={Object.keys(data.displays)}
              value={device}
              onChange={pick}
            />
          )}
          {screens.length > 1 && (
            <Picker
              label="Display"
              value={"Display " + (index + 1)}
              options={screens.map((_, i) => "Display " + (i + 1))}
              onChange={(v) => select(Number(v.slice(8)) - 1)}
            />
          )}
          <Button
            size="sm"
            aria-haspopup="dialog"
            onClick={() => {
              open(true);
              fail("");
            }}
          >
            Add device
          </Button>
          <Button
            size="sm"
            className="settings-button"
            aria-haspopup="dialog"
            onClick={() => showSettings(true)}
          >
            Settings
          </Button>
        </div>
      </header>
      {adding && (
        <DeviceForm
          platforms={data.platforms}
          cancel={() => open(false)}
          done={(ip) => {
            pick(ip);
            open(false);
          }}
        />
      )}
      {settingsOpen && (
        <SettingsForm
          settings={data.settings}
          close={() => showSettings(false)}
          onSave={(settings) => {
            set((previous) => ({ ...previous, settings }));
            showSettings(false);
          }}
        />
      )}
      {marketplaceOpen ? <Marketplace {...marketplace} versions={versions} onSelect={selectFace} /> : displays}
      {selectedFace && <ArchiveDialog
        face={selectedFace}
        isInstalled={data.clockfaces.includes(selectedFace.name)}
        version={versions[selectedFace.name]}
        close={() => selectFace(null)}
        onDelete={removeClockface}
        onChange={refreshClockfaces}
      />}
    </>
  );
}
createRoot(document.getElementById("root")).render(<App />);
