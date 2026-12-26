import { isEventKind } from "@agent-wechat/shared";
import { Archive, Download, FileText, FolderOpen, RefreshCw, Search, Star } from "lucide-react";
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { Connection } from "../../connection.ts";
import { emojiText } from "../../emoji-text.ts";
import { fileSize } from "../../file-size.ts";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import type { AppPanelProps } from "../types.ts";
import { archiveFileItemFromHub, downloadFileItem } from "./files-actions.ts";
import { categoryLabel, formatFileTime } from "./files-format.ts";
import { fileChangeKind, FilesIndexer, FILE_CATEGORIES, type FileCategory } from "./files-indexer.ts";
import { archiveAvailable, filesStore, revealArchivedFile, type FileItem } from "./files-store.ts";
import "./files-panel.css";

/** Right-side panel app listing every file indexed for the active thread. */
export function FilesPanel({ scope, conversationTitle, client, chatBridge }: AppPanelProps) {
  const { serverId, accountId, threadId } = scope;
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<FileCategory | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanned, setScanned] = useState(0);

  const map = useSyncExternalStore(filesStore.subscribe, filesStore.snapshot);
  const threadState = filesStore.forScope(map, serverId, accountId, threadId);
  const { items, status, error } = threadState;
  const connection = chatBridge?.connection;
  const desktop = archiveAvailable();

  const reload = useCallback(() => {
    void filesStore.load(client, serverId, accountId, threadId, { threadId, category, q: query });
  }, [client, serverId, accountId, threadId, category, query]);

  const indexer = useMemo(
    () =>
      new FilesIndexer({
        client,
        serverId,
        accountId,
        native: connection?.session.client,
        onFlush: reload,
      }),
    [client, serverId, accountId, connection, reload],
  );

  useEffect(reload, [reload]);

  // Backfill this thread's history once when the panel opens.
  useEffect(() => {
    setScanning(true);
    setScanned(0);
    void indexer
      .backfillThread(threadId, (progress) => {
        setScanned(progress.scanned);
        setScanning(!progress.complete);
      })
      .finally(() => {
        setScanning(false);
        reload();
      });
    return () => indexer.dispose();
  }, [indexer, threadId, reload]);

  // Live tap: index files as messages arrive or change in this thread.
  useEffect(() => {
    if (!connection) return;
    return connection.session.onEvent((event, account) => {
      if (account !== accountId) return;
      if (isEventKind(event, "message.recalled")) {
        if (event.data.threadId === threadId && event.data.messageId) {
          indexer.enqueueRecalled(threadId, event.data.messageId);
        }
        return;
      }
      if (isEventKind(event, "message.committed")) {
        const data = event.data;
        if (data.threadId !== threadId) return;
        void connection.session.client
          .message(accountId, data.messageId)
          .then((message) => indexer.enqueueMessage(message))
          .catch(() => {});
        return;
      }
      if (isEventKind(event, "message.updated")) {
        const data = event.data;
        if (data.threadId !== threadId) return;
        const change = fileChangeKind(data.change);
        if (change === "recalled") {
          indexer.enqueueRecalled(threadId, data.messageId);
          return;
        }
        if (data.change !== undefined && change === null) return;
        void connection.session.client
          .message(accountId, data.messageId)
          .then((message) => indexer.enqueueMessage(message))
          .catch(() => {});
      }
    });
  }, [connection, accountId, threadId, indexer]);

  const contextLabel = conversationTitle.trim() || t("sidePanel.title");
  const jump = chatBridge?.jumpToMessage;

  return (
    <div className="files-panel">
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
      </div>

      {scanning && (
        <div className="files-sync" role="status">
          <span>{t("files.syncProgress", { count: scanned })}</span>
        </div>
      )}

      {status === "loading" && items.length === 0 ? (
        <div className="side-panel-placeholder" role="status">
          <Spinner size="md" />
          <p>{t("files.loading")}</p>
        </div>
      ) : status === "error" && items.length === 0 ? (
        <div className="side-panel-placeholder" role="alert">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <FileText size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("files.loadFailed")}</h3>
          <p>{error || t("files.emptyHint", { name: contextLabel })}</p>
          <button type="button" className="files-retry-btn" onClick={reload}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("files.retry")}</span>
          </button>
        </div>
      ) : items.length === 0 ? (
        <div className="side-panel-placeholder">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <FileText size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("files.emptyTitle")}</h3>
          <p>{t("files.emptyHint", { name: contextLabel })}</p>
        </div>
      ) : (
        <ul className="files-list">
          {items.map((item) => (
            <FileRow
              key={item.id}
              item={item}
              client={client}
              connection={connection}
              accountId={accountId}
              serverId={serverId}
              threadId={threadId}
              desktop={desktop}
              onJump={jump}
            />
          ))}
        </ul>
      )}
    </div>
  );
}

function FileRow({
  item,
  client,
  connection,
  accountId,
  serverId,
  threadId,
  desktop,
  onJump,
}: {
  item: FileItem;
  client: AppsClient;
  connection?: Connection;
  accountId: string;
  serverId: string;
  threadId: string;
  desktop: boolean;
  onJump?: (threadId: string, messageId: string) => void;
}) {
  const [actionError, setActionError] = useState<string | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [archiving, setArchiving] = useState(false);

  const download = () => {
    if (!connection || downloading) return;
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
    if (!connection || archiving || item.isArchived) return;
    setArchiving(true);
    setActionError(null);
    void archiveFileItemFromHub(connection, accountId, item)
      .then((result) => filesStore.setArchived(client, serverId, accountId, threadId, item.id, true, result.archiveRelPath))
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
          onClick={() => void filesStore.toggleStar(client, serverId, accountId, threadId, item.id, !item.isStarred)}
        >
          <Star size={14} strokeWidth={1.8} fill={item.isStarred ? "currentColor" : "none"} />
        </IconButton>
        {item.archiveRelPath && desktop && (
          <IconButton size="sm" className="files-reveal" label={t("files.reveal")} onClick={reveal}>
            <FolderOpen size={14} strokeWidth={1.8} />
          </IconButton>
        )}
        {connection && (
          <IconButton size="sm" className="files-download" label={t("files.download")} disabled={downloading} onClick={download}>
            <Download size={14} strokeWidth={1.8} />
          </IconButton>
        )}
        {connection && desktop && !item.isArchived && (
          <IconButton size="sm" className="files-archive" label={t("files.archive")} disabled={archiving} onClick={archive}>
            {archiving ? <Spinner size="xs" /> : <Archive size={14} strokeWidth={1.8} />}
          </IconButton>
        )}
        {onJump && (
          <button type="button" className="files-jump" onClick={() => onJump(threadId, item.messageId)}>
            {t("files.jumpToMessage")}
          </button>
        )}
      </div>
    </li>
  );
}
