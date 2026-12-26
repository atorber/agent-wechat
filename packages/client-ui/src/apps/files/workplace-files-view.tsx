import { Archive, Download, FileText, FolderOpen, Pause, Play, RefreshCw, Search, Star } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { Connection } from "../../connection.ts";
import { emojiText } from "../../emoji-text.ts";
import { fileSize } from "../../file-size.ts";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import { archiveFileItemFromHub, downloadFileItem } from "./files-actions.ts";
import { categoryLabel, formatFileTime } from "./files-format.ts";
import { FilesIndexer, FILE_CATEGORIES, type FileCategory } from "./files-indexer.ts";
import { archiveAvailable, filesStore, revealArchivedFile, type FileItem } from "./files-store.ts";
import "./files-panel.css";

export type WorkplaceFilesViewProps = {
  serverId: string;
  accountId: string;
  client: AppsClient;
  connection: Connection;
  resolveThreadName: (threadId: string) => string;
  onBack: () => void;
  onJumpToMessage: (threadId: string, messageId: string) => void;
};

/** Full-page Workplace Files hub listing files across all chats. */
export function WorkplaceFilesView({ serverId, accountId, client, connection, resolveThreadName, onBack, onJumpToMessage }: WorkplaceFilesViewProps) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<FileCategory | null>(null);
  const [starred, setStarred] = useState(false);
  const [archived, setArchived] = useState(false);
  const [threadIds, setThreadIds] = useState<string[]>([]);
  const [threadFilter, setThreadFilter] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanned, setScanned] = useState(0);
  const [paused, setPaused] = useState(false);

  const map = useSyncExternalStore(filesStore.subscribe, filesStore.snapshot);
  const threadId = threadFilter ?? undefined;
  const accountState = filesStore.forScope(map, serverId, accountId, threadId);
  const { items, status, error, stats } = accountState;
  const desktop = archiveAvailable();

  const filters = useMemo(
    () => ({ threadId, category, q: query, starred: starred || undefined, archived: archived || undefined }),
    [threadId, category, query, starred, archived],
  );

  const reload = useCallback(() => {
    void filesStore.load(client, serverId, accountId, threadId, filters);
  }, [client, serverId, accountId, threadId, filters]);

  const indexer = useMemo(
    () =>
      new FilesIndexer({
        client,
        serverId,
        accountId,
        native: connection.session.client,
        onFlush: reload,
      }),
    [client, serverId, accountId, connection, reload],
  );

  useEffect(reload, [reload]);

  // Enumerate chats for the thread filter and background backfill.
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const ids: string[] = [];
      const seen = new Set<string>();
      let cursor: string | undefined;
      try {
        do {
          const page = await connection.session.client.threads(accountId, { limit: 200, ...(cursor ? { cursor } : {}) });
          for (const item of page.items) {
            const id = (item as { id?: string }).id;
            if (id && !seen.has(id)) {
              seen.add(id);
              ids.push(id);
            }
          }
          cursor = page.nextCursor ?? undefined;
        } while (cursor);
      } catch {
        /* The list still shows indexed items. */
      }
      if (!cancelled) setThreadIds(ids);
    })();
    return () => {
      cancelled = true;
    };
  }, [connection, accountId]);

  const runBackfill = useCallback(() => {
    setScanning(true);
    setScanned(0);
    void indexer
      .backfillAccount(threadIds, (progress) => {
        setScanned(progress.scanned);
        setScanning(!progress.complete);
      })
      .finally(() => {
        setScanning(false);
        reload();
      });
  }, [indexer, threadIds, reload]);

  useEffect(() => () => indexer.dispose(), [indexer]);

  // Start a background backfill once the chat list arrives.
  const firstRun = useRef(false);
  useEffect(() => {
    if (threadIds.length === 0 || scanning || firstRun.current) return;
    firstRun.current = true;
    setPaused(false);
    runBackfill();
  }, [threadIds, scanning, runBackfill]);

  const refresh = () => {
    indexer.resume();
    setPaused(false);
    runBackfill();
  };

  const togglePause = () => {
    if (paused) {
      indexer.resume();
      setPaused(false);
      runBackfill();
    } else {
      indexer.pause();
      setPaused(true);
    }
  };

  return (
    <section className="workplace-files" aria-label={t("sidePanel.apps.files.label")}>
      <div className="workplace-files-header">
        <div className="workplace-files-title-group">
          <IconButton size="sm" label={t("workplace.back")} onClick={onBack}>
            <FileText size={17} strokeWidth={1.8} />
          </IconButton>
          <span className="workplace-files-badge" aria-hidden="true">
            <FileText size={18} strokeWidth={1.9} />
          </span>
          <div>
            <h2>{t("sidePanel.apps.files.label")}</h2>
            <p>{t("files.workplaceSubtitle")}</p>
          </div>
        </div>
        <div className="workplace-files-actions">
          <IconButton size="sm" label={paused ? t("files.resumeSync") : t("files.pauseSync")} onClick={togglePause} disabled={!scanning && !paused}>
            {paused ? <Play size={15} strokeWidth={1.8} /> : <Pause size={15} strokeWidth={1.8} />}
          </IconButton>
          <IconButton size="sm" label={t("workplace.refresh")} onClick={refresh}>
            <RefreshCw size={16} strokeWidth={1.75} />
          </IconButton>
        </div>
      </div>

      {stats && (
        <div className="files-stats" role="status">
          <span className="files-stat">{t("files.statsTotal", { count: stats.total })}</span>
          <span className="files-stat">{t("files.statsStarred", { count: stats.starred })}</span>
          <span className="files-stat">{t("files.statsArchived", { count: stats.archived })}</span>
          {FILE_CATEGORIES.filter((value) => value !== "other" && stats.byCategory[value] > 0).map((value) => (
            <span key={value} className="files-stat">
              {categoryLabel(value)} · {stats.byCategory[value]}
            </span>
          ))}
        </div>
      )}

      <div className="files-toolbar">
        <label className="files-search">
          <Search size={14} strokeWidth={1.8} aria-hidden="true" />
          <input
            type="text"
            value={query}
            placeholder={t("files.searchPlaceholder")}
            aria-label={t("files.searchPlaceholder")}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
      </div>

      <div className="files-categories" role="tablist" aria-label={t("files.categoryLabel")}>
        <button
          type="button"
          role="tab"
          aria-selected={category === null}
          className={`files-pill${category === null ? " active" : ""}`}
          onClick={() => setCategory(null)}
        >
          {t("files.categoryAll")}
        </button>
        {FILE_CATEGORIES.filter((value) => value !== "other").map((value) => (
          <button
            key={value}
            type="button"
            role="tab"
            aria-selected={category === value}
            className={`files-pill${category === value ? " active" : ""}`}
            onClick={() => setCategory(value)}
          >
            {categoryLabel(value)}
          </button>
        ))}
        <button
          type="button"
          role="tab"
          aria-selected={starred}
          className={`files-pill${starred ? " active" : ""}`}
          onClick={() => setStarred((value) => !value)}
        >
          {t("files.filterStarred")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={archived}
          className={`files-pill${archived ? " active" : ""}`}
          onClick={() => setArchived((value) => !value)}
        >
          {t("files.filterArchived")}
        </button>
      </div>

      {threadIds.length > 0 && (
        <div className="files-threads" role="tablist" aria-label={t("files.threadLabel")}>
          <button
            type="button"
            role="tab"
            aria-selected={threadFilter === null}
            className={`files-pill${threadFilter === null ? " active" : ""}`}
            onClick={() => setThreadFilter(null)}
          >
            {t("files.allThreads")}
          </button>
          {threadIds.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={threadFilter === id}
              className={`files-pill${threadFilter === id ? " active" : ""}`}
              onClick={() => setThreadFilter(id)}
            >
              {emojiText(resolveThreadName(id))}
            </button>
          ))}
        </div>
      )}

      {scanning && (
        <div className="files-sync" role="status">
          <span>{t("files.syncProgress", { count: scanned })}</span>
        </div>
      )}

      {status === "loading" && items.length === 0 ? (
        <div className="workplace-empty" role="status">
          <Spinner size="md" />
          <p>{t("files.loading")}</p>
        </div>
      ) : status === "error" && items.length === 0 ? (
        <div className="workplace-empty" role="alert">
          <span className="workplace-empty-icon" aria-hidden="true">
            <FileText size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("files.loadFailed")}</h3>
          <p>{error || t("files.workplaceEmptyHint")}</p>
          <button type="button" className="files-retry-btn" onClick={reload}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("files.retry")}</span>
          </button>
        </div>
      ) : items.length === 0 ? (
        <div className="workplace-empty">
          <span className="workplace-empty-icon" aria-hidden="true">
            <FileText size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("files.emptyTitle")}</h3>
          <p>{t("files.workplaceEmptyHint")}</p>
        </div>
      ) : (
        <ul className="files-list files-list-wide">
          {items.map((item) => (
            <WorkplaceFileRow
              key={item.id}
              item={item}
              client={client}
              connection={connection}
              serverId={serverId}
              accountId={accountId}
              scopeThreadId={threadId}
              desktop={desktop}
              resolveThreadName={resolveThreadName}
              onJumpToMessage={onJumpToMessage}
            />
          ))}
        </ul>
      )}
    </section>
  );
}

function WorkplaceFileRow({
  item,
  client,
  connection,
  serverId,
  accountId,
  scopeThreadId,
  desktop,
  resolveThreadName,
  onJumpToMessage,
}: {
  item: FileItem;
  client: AppsClient;
  connection: Connection;
  serverId: string;
  accountId: string;
  scopeThreadId?: string;
  desktop: boolean;
  resolveThreadName: (threadId: string) => string;
  onJumpToMessage: (threadId: string, messageId: string) => void;
}) {
  const [actionError, setActionError] = useState<string | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [archiving, setArchiving] = useState(false);

  const download = () => {
    if (downloading) return;
    setDownloading(true);
    setActionError(null);
    void downloadFileItem(connection, accountId, item)
      .catch((error) => setActionError(error instanceof Error ? error.message : t("files.downloadFailed")))
      .finally(() => setDownloading(false));
  };

  const reveal = () => {
    if (!item.archiveRelPath) return;
    setActionError(null);
    void revealArchivedFile(item.archiveRelPath).catch((error) => setActionError(error instanceof Error ? error.message : t("files.downloadFailed")));
  };

  const archive = () => {
    if (archiving || item.isArchived) return;
    setArchiving(true);
    setActionError(null);
    void archiveFileItemFromHub(connection, accountId, item)
      .then((result) => filesStore.setArchived(client, serverId, accountId, scopeThreadId, item.id, true, result.archiveRelPath))
      .catch((error) => setActionError(error instanceof Error ? error.message : t("files.archiveFailed")))
      .finally(() => setArchiving(false));
  };

  return (
    <li className="files-row">
      <span className="files-row-icon" aria-hidden="true">
        <FileText size={18} strokeWidth={1.7} />
      </span>
      <div className="files-row-body">
        <span className="files-row-name" title={item.fileName}>
          {emojiText(item.fileName)}
        </span>
        <span className="files-row-meta">
          <button type="button" className="files-origin-link" onClick={() => onJumpToMessage(item.threadId, item.messageId)}>
            {emojiText(resolveThreadName(item.threadId))}
          </button>
          {item.fileSize != null && <span>{fileSize(item.fileSize)}</span>}
          {item.senderName && <span>{t("files.fromSender", { name: emojiText(item.senderName) })}</span>}
          <span>{formatFileTime(item.messageAt)}</span>
        </span>
        {actionError && (
          <span className="files-row-error" role="alert">
            {actionError}
          </span>
        )}
      </div>
      <div className="files-row-badges">
        {item.isRecalled && <span className="files-badge">{t("files.recalled")}</span>}
        {item.isArchived && <span className="files-badge">{t("files.archived")}</span>}
      </div>
      <div className="files-row-actions">
        <IconButton
          size="sm"
          className="files-star"
          label={item.isStarred ? t("files.unstar") : t("files.star")}
          onClick={() => void filesStore.toggleStar(client, serverId, accountId, scopeThreadId, item.id, !item.isStarred)}
        >
          <Star size={14} strokeWidth={1.8} fill={item.isStarred ? "currentColor" : "none"} />
        </IconButton>
        {item.archiveRelPath && desktop && (
          <IconButton size="sm" className="files-reveal" label={t("files.reveal")} onClick={reveal}>
            <FolderOpen size={14} strokeWidth={1.8} />
          </IconButton>
        )}
        <IconButton size="sm" className="files-download" label={t("files.download")} disabled={downloading} onClick={download}>
          <Download size={14} strokeWidth={1.8} />
        </IconButton>
        {desktop && !item.isArchived && (
          <IconButton size="sm" className="files-archive" label={t("files.archive")} disabled={archiving} onClick={archive}>
            {archiving ? <Spinner size="xs" /> : <Archive size={14} strokeWidth={1.8} />}
          </IconButton>
        )}
      </div>
    </li>
  );
}
