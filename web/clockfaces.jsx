import React, { useEffect, useRef, useState } from "react";
import CodeMirror from "codemirror";
import "codemirror/mode/lua/lua.js";
import { unzipSync, zipSync } from "fflate";
import { Download } from "lucide-react";
import { Button } from "@/components/ui/pixelact-ui/button";

const repository =
  "https://raw.githubusercontent.com/Drun555/PAPG-Community-Clockfaces/main/";
const sourceName = "clockface.lua";
const maxArchiveSize = 32 * 1024 * 1024;
const maxSourceSize = 2_000_000;
const validVersion = /^(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){1,2}$/;

export function hasUpdate(installed, available) {
  if (typeof installed !== "string" || typeof available !== "string" ||
    !validVersion.test(installed) || !validVersion.test(available)) return false;
  const current = installed.split(".").map(BigInt);
  const next = available.split(".").map(BigInt);
  for (let index = 0; index < 3; index++) {
    const a = current[index] ?? 0n;
    const b = next[index] ?? 0n;
    if (a !== b) return b > a;
  }
  return false;
}

function repositoryUrl(path) {
  if (typeof path !== "string" || !path) throw Error("Missing repository path");
  const url = new URL(path, repository);
  if (!url.href.startsWith(repository)) throw Error("Invalid repository path");
  return url;
}

async function download(path, signal) {
  const response = await fetch(repositoryUrl(path), { signal, cache: "no-cache" });
  if (!response.ok) throw Error(`Download failed (HTTP ${response.status}).`);
  return response;
}

async function readArchive(path, signal) {
  const response = await download(path, signal);
  if (Number(response.headers.get("Content-Length")) > maxArchiveSize)
    throw Error("ZIP exceeds 32 MiB.");
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length > maxArchiveSize) throw Error("ZIP exceeds 32 MiB.");
  const files = new Set();
  const entries = unzipSync(bytes, {
    filter({ name, originalSize }) {
      if (files.has(name)) throw Error(`Duplicate ZIP entry: ${name}`);
      files.add(name);
      if (name !== sourceName) return false;
      if (originalSize > maxSourceSize) throw Error("clockface.lua is too large.");
      return true;
    },
  });
  if (!entries[sourceName])
    throw Error("The ZIP must contain clockface.lua at its root.");
  const source = new TextDecoder("utf-8", { fatal: true }).decode(entries[sourceName]);
  const name = decodeURIComponent(repositoryUrl(path).pathname.split("/").at(-1));
  return {
    name,
    bytes,
    source,
    files: [...files].filter((file) => !file.endsWith("/")),
  };
}

function editedArchive(bytes, source) {
  const lua = new TextEncoder().encode(source);
  if (lua.length > maxSourceSize) throw Error("clockface.lua is too large.");
  let size = lua.length;
  const entries = unzipSync(bytes, {
    filter({ name, originalSize }) {
      if (name === sourceName) return false;
      if (name === "__proto__") throw Error(`Cannot repack ZIP entry: ${name}`);
      size += originalSize;
      if (size > maxArchiveSize) throw Error("ZIP contents exceed 32 MiB.");
      return true;
    },
  });
  entries[sourceName] = lua;
  return zipSync(entries);
}

function FaceCredits({ face }) {
  return (
    <span className="face-credits">
      {face.author && <small>By {face.author}</small>}
      {face.tags?.length > 0 && (
        <span className="face-tags" aria-label="Tags">
          {face.tags.map((tag) => <span key={tag}>{tag}</span>)}
        </span>
      )}
    </span>
  );
}

export function ArchiveDialog({ face, isInstalled, version, close, onChange, onDelete }) {
  const dialog = useRef(null);
  const editorHost = useRef(null);
  const editor = useRef(null);
  const [archive, setArchive] = useState(null);
  const [error, setError] = useState("");
  const [installing, setInstalling] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const busy = installing || deleting;
  const [completed, setCompleted] = useState(false);
  const [warnings, setWarnings] = useState([]);
  const updating = isInstalled && hasUpdate(version, face.version);
  const canSave = !isInstalled || updating;

  useEffect(() => {
    const element = dialog.current;
    element.showModal();
    return () => element.close();
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    if (!face.zip) return;
    readArchive(face.zip, controller.signal)
      .then((value) => {
        if (!controller.signal.aborted) setArchive(value);
      })
      .catch((e) => {
        if (!controller.signal.aborted) setError(e.message);
      });
    return () => controller.abort();
  }, [face.zip, face.version]);

  useEffect(() => {
    if (!archive) return;
    const instance = CodeMirror(editorHost.current, {
      value: archive.source,
      mode: "lua",
      lineNumbers: true,
      lineWrapping: true,
      indentUnit: 2,
      screenReaderLabel: sourceName,
      readOnly: !canSave || installing || completed,
    });
    editor.current = instance;
    return () => {
      instance.getWrapperElement().remove();
      editor.current = null;
    };
  }, [archive]);

  useEffect(() => {
    editor.current?.setOption("readOnly", !canSave || installing || completed);
  }, [canSave, installing, completed]);

  async function install() {
    if (!editor.current || !canSave || completed) return;
    setInstalling(true);
    setError("");
    try {
      const source = editor.current.getValue();
      const bytes = source === archive.source.replace(/\r\n?/g, "\n")
        ? archive.bytes
        : editedArchive(archive.bytes, source);
      const query = new URLSearchParams({ name: archive.name });
      if (updating) {
        query.set("from", version);
        query.set("version", face.version);
      }
      const operation = updating ? "update" : "install";
      const response = await fetch(`/api/clockfaces/${operation}?${query}`, {
        method: "POST",
        headers: { "Content-Type": "application/zip" },
        body: bytes,
      });
      const result = await response.json();
      if (!response.ok) throw Error(result.error);
      setCompleted(true);
      setWarnings(result.errors ?? []);
      onChange();
    } catch (e) {
      setError(e.message);
    } finally {
      setInstalling(false);
    }
  }

  async function remove() {
    if (busy || !window.confirm(`Delete ${face.title} from Clockfaces?`)) return;
    setDeleting(true);
    setError("");
    try {
      const issues = await onDelete(face.name);
      if (issues.length) setError(`Deleted. Could not clear ${issues.join(" · ")}`);
      else close();
    } catch (e) {
      setError(e.message);
    } finally {
      setDeleting(false);
    }
  }

  return (
    <dialog
      ref={dialog}
      className="device-dialog archive-dialog"
      aria-labelledby="archive-title"
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) close();
      }}
    >
      <header className="archive-header">
        <h2 id="archive-title">{face.title}</h2>
        <Button type="button" onClick={close} disabled={busy}>
          Close
        </Button>
      </header>
      <div className={face.zip ? "archive-content" : undefined}>
          {archive ? (
          <section className="archive-editor" aria-label={sourceName}>
            <div className="archive-filename">{sourceName}</div>
            <div className="archive-editor-host" ref={editorHost} />
          </section>
          ) : face.zip && <p className="archive-status">{error ? "ZIP unavailable." : "Downloading ZIP…"}</p>}
          <aside className="archive-files" aria-label="Archive actions">
            {face.description && <p>{face.description}</p>}
            <FaceCredits face={face} />
            {archive && <>
            <h2>Files</h2>
            <ul>
              {archive.files.map((file) => <li key={file}>{file}</li>)}
            </ul>
            </>}
            <Button
              type="button"
              variant="success"
              className="archive-install"
              onClick={install}
              disabled={!archive || busy || !canSave || completed}
            >
              <Download size={16} aria-hidden="true" />
              {completed || !canSave ? "Installed" : updating
                ? installing ? "Updating…" : "Update"
                : installing ? "Installing…" : "Install"}
            </Button>
            {isInstalled && (
              <Button type="button" variant="destructive" className="archive-delete" onClick={remove} disabled={busy}>
                {deleting ? "Deleting…" : "Delete"}
              </Button>
            )}
            {warnings.length > 0 && <p role="alert">Could not reload on {warnings.join(" · ")}</p>}
            {error && <p role="alert">{error}</p>}
          </aside>
        </div>
    </dialog>
  );
}

export function useMarketplace(open) {
  const [faces, setFaces] = useState(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const controller = new AbortController();
    let timer;
    async function load() {
      try {
        const response = await download("manifest.json", controller.signal);
        const manifest = await response.json();
        if (!Array.isArray(manifest)) throw Error("Invalid clockface manifest.");
        const entries = manifest.map((face) => {
          const zip = repositoryUrl(face.zip);
          return {
            ...face,
            name: decodeURIComponent(zip.pathname.split("/").at(-1)),
            zip: zip.href,
            thumbnail: face.thumbnail ? repositoryUrl(face.thumbnail).href : null,
          };
        });
        if (!controller.signal.aborted) {
          setFaces(entries);
          setError("");
        }
      } catch (e) {
        if (!controller.signal.aborted) setError(e.message);
      } finally {
        if (!controller.signal.aborted) timer = setTimeout(load, 60_000);
      }
    }
    load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [open]);

  return { faces, error };
}

export default function Marketplace({ faces, error, versions, onSelect }) {
  return (
    <main className="community" aria-label="Marketplace">
      {!faces && (
        <p role={error ? "alert" : "status"}>{error || "Loading clockfaces…"}</p>
      )}
      {faces?.length === 0 && <p role="status">No community clockfaces available.</p>}
      {faces?.length > 0 && (
        <div className="community-grid">
          {faces.map((face) => {
            const resolution = face.resolution && `${face.resolution.width} × ${face.resolution.height}`;
            return (
              <button
                key={face.zip}
                type="button"
                className="community-card"
                aria-haspopup="dialog"
                onClick={() => onSelect(face)}
              >
                <span className="community-thumbnail">
                  {face.thumbnail && <img src={face.thumbnail} alt="" loading="lazy" />}
                  {Object.hasOwn(versions, face.name) && (
                    hasUpdate(versions[face.name], face.version)
                      ? <span className="update-badge">Update</span>
                      : <span className="installed-badge">Installed</span>
                  )}
                </span>
                <span className="community-card-copy">
                  <strong>{face.title}</strong>
                  {face.description && <span>{face.description}</span>}
                  {resolution && <small>{resolution}</small>}
                  <FaceCredits face={face} />
                </span>
              </button>
            );
          })}
        </div>
      )}
    </main>
  );
}
