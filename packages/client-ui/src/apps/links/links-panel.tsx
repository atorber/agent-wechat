import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Link2, RefreshCw, Search, Star } from "lucide-react";
import { ArticleReaderDialog } from "../../article-reader.tsx";
import { t } from "../../i18n.ts";
import { CloseButton, IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppPanelProps } from "../types.ts";
import type { LinkSourceKind } from "./extract-links.ts";
import { LinkCard } from "./link-card.tsx";
import { backfillThreadLinks, LinksLiveIndexer } from "./links-indexer.ts";
import { linksStore, type LinkItem, type LinksQuery } from "./links-store.ts";
import "./links-panel.css";

const SOURCE_FILTERS: ReadonlyArray<{ id: string; value: LinkSourceKind | undefined; label: () => string }> = [
  { id: "all", value: undefined, label: () => t("links.filterAll") },
  { id: "wechat_article", value: "wechat_article", label: () => t("links.kindArticle") },
  { id: "online_doc", value: "online_doc", label: () => t("links.kindDoc") },
  { id: "web_link", value: "web_link", label: () => t("links.kindWeb") },
];

/** Docked 4th-column side panel collecting and organizing links in the active chat. */
export function LinksPanel({ scope, conversationTitle, client, chatBridge }: AppPanelProps) {
  const { serverId, accountId, threadId } = scope;
  const connection = chatBridge?.connection;

  const [sourceKind, setSourceKind] = useState<LinkSourceKind | undefined>(undefined);
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [starredOnly, setStarredOnly] = useState(false);
  const [activeTag, setActiveTag] = useState<string | undefined>(undefined);
  const [searchText, setSearchText] = useState("");
  const [readingItem, setReadingItem] = useState<LinkItem | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const query = useMemo<LinksQuery>(
    () => ({
      serverId,
      accountId,
      threadId,
      filter: {
        sourceKind,
        unreadOnly: unreadOnly || undefined,
        starred: starredOnly || undefined,
        tag: activeTag,
        q: searchText.trim() || undefined,
      },
    }),
    [serverId, accountId, threadId, sourceKind, unreadOnly, starredOnly, activeTag, searchText],
  );

  const queryRef = useRef(query);
  queryRef.current = query;

  const snapshot = useSyncExternalStore(linksStore.subscribe, linksStore.snapshot);
  const listState = linksStore.forQuery(snapshot, query);
  const backfill = linksStore.backfillFor(snapshot, serverId, accountId, threadId);

  const reload = useCallback(() => {
    void linksStore.load(client, query);
  }, [client, query]);

  useEffect(() => {
    reload();
  }, [reload]);

  useEffect(() => {
    if (!connection) return;
    const controller = new AbortController();
    const live = new LinksLiveIndexer({
      appsClient: client,
      session: connection.session,
      serverId,
      accountId,
      threadId,
      onIngested: () => {
        void linksStore.load(client, queryRef.current);
      },
    });
    live.start();

    void backfillThreadLinks({
      appsClient: client,
      hubClient: connection.session.client,
      serverId,
      accountId,
      threadId,
      signal: controller.signal,
      onProgress: (progress) => {
        linksStore.setBackfillProgress(serverId, accountId, progress, threadId);
      },
    }).then((result) => {
      if (!controller.signal.aborted && result.indexedLinks > 0) {
        void linksStore.load(client, queryRef.current);
      }
    });

    return () => {
      controller.abort();
      live.stop();
    };
  }, [client, connection, serverId, accountId, threadId]);

  const handleSync = () => {
    if (!connection) {
      reload();
      return;
    }
    void backfillThreadLinks({
      appsClient: client,
      hubClient: connection.session.client,
      serverId,
      accountId,
      threadId,
      force: true,
      onProgress: (progress) => {
        linksStore.setBackfillProgress(serverId, accountId, progress, threadId);
      },
    }).then(() => {
      reload();
    });
  };

  const handleToggleRead = (item: LinkItem) => {
    setActionError(null);
    void linksStore.patchItem(client, item, { isRead: !item.isRead }).catch((err) => {
      setActionError(err instanceof Error ? err.message : t("links.updateFailed"));
    });
  };

  const handleToggleStar = (item: LinkItem) => {
    setActionError(null);
    void linksStore.patchItem(client, item, { isStarred: !item.isStarred }).catch((err) => {
      setActionError(err instanceof Error ? err.message : t("links.updateFailed"));
    });
  };

  const handleUpdateTags = (item: LinkItem, nextTags: string[]) => {
    setActionError(null);
    void linksStore.patchItem(client, item, { tags: nextTags }).catch((err) => {
      setActionError(err instanceof Error ? err.message : t("links.updateFailed"));
    });
  };

  const handleReadArticle = (item: LinkItem) => {
    setReadingItem(item);
    if (!item.isRead) {
      void linksStore.patchItem(client, item, { isRead: true }).catch(() => {});
    }
  };

  const handleSummarize = (item: LinkItem) => {
    void linksStore.summarize(client, item, connection?.session.client);
  };

  const contextLabel = conversationTitle.trim() || t("sidePanel.title");

  return (
    <div className="links-panel">
      <div className="links-search-row">
        <label className="links-search-box">
          <Search size={14} strokeWidth={1.8} className="links-search-icon" aria-hidden="true" />
          <input
            type="search"
            className="links-search-input"
            value={searchText}
            placeholder={t("links.searchPlaceholder")}
            aria-label={t("links.searchPlaceholder")}
            onChange={(event) => setSearchText(event.target.value)}
          />
        </label>
        <IconButton size="sm" variant="surface" className="links-sync-btn" label={t("links.syncChat")} disabled={backfill.running} onClick={handleSync}>
          {backfill.running ? <Spinner size="xs" /> : <RefreshCw size={14} strokeWidth={1.8} />}
        </IconButton>
      </div>

      <div className="links-filters-row" role="toolbar" aria-label={t("links.filtersLabel")}>
        {SOURCE_FILTERS.map((option) => (
          <button
            key={option.id}
            type="button"
            className={`links-filter-pill${sourceKind === option.value ? " active" : ""}`}
            aria-pressed={sourceKind === option.value}
            onClick={() => setSourceKind(option.value)}
          >
            {option.label()}
          </button>
        ))}
        <button
          type="button"
          className={`links-filter-pill${unreadOnly ? " active" : ""}`}
          aria-pressed={unreadOnly}
          onClick={() => setUnreadOnly((prev) => !prev)}
        >
          {t("links.filterUnread")}
        </button>
        <button
          type="button"
          className={`links-filter-pill${starredOnly ? " active" : ""}`}
          aria-pressed={starredOnly}
          onClick={() => setStarredOnly((prev) => !prev)}
        >
          <Star size={11} strokeWidth={2} fill={starredOnly ? "currentColor" : "none"} aria-hidden="true" />
          <span>{t("links.filterStarred")}</span>
        </button>
      </div>

      {activeTag && (
        <div className="links-active-tag-bar">
          <span className="links-active-tag-chip">
            <span>#{activeTag}</span>
            <CloseButton size="2xs" label={t("links.clearTagFilter")} onClick={() => setActiveTag(undefined)} />
          </span>
        </div>
      )}

      {backfill.running && (
        <div className="links-backfill-status" role="status">
          <Spinner size="xs" />
          <span>{t("links.syncingChat")}</span>
        </div>
      )}

      {(actionError || (listState.error && listState.items.length > 0)) && (
        <div className="links-inline-error" role="alert">
          <span>{actionError || listState.error}</span>
        </div>
      )}

      {listState.status === "loading" && listState.items.length === 0 ? (
        <div className="side-panel-placeholder" role="status">
          <Spinner size="md" />
          <p>{t("links.loading")}</p>
        </div>
      ) : listState.status === "error" && listState.items.length === 0 ? (
        <div className="side-panel-placeholder" role="alert">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <Link2 size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("links.loadFailed")}</h3>
          <p>{listState.error || t("links.emptyHint", { name: contextLabel })}</p>
          <button type="button" className="links-retry-btn" onClick={reload}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("links.retry")}</span>
          </button>
        </div>
      ) : listState.items.length === 0 ? (
        <div className="side-panel-placeholder">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <Link2 size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("links.emptyTitle")}</h3>
          <p>{t("links.emptyHint", { name: contextLabel })}</p>
        </div>
      ) : (
        <div className="links-list-scroll">
          <div className="links-list">
            {listState.items.map((item) => (
              <LinkCard
                key={item.id}
                item={item}
                compact
                canReadArticle={Boolean(connection)}
                summarizing={Boolean(snapshot.summarizingIds[item.id])}
                summaryError={snapshot.summaryErrors[item.id]}
                onReadArticle={handleReadArticle}
                onToggleRead={handleToggleRead}
                onToggleStar={handleToggleStar}
                onUpdateTags={handleUpdateTags}
                onSummarize={handleSummarize}
                onSelectTag={(tag) => setActiveTag(tag)}
                onJumpToMessage={chatBridge?.jumpToMessage}
              />
            ))}
          </div>
          {listState.nextCursor && (
            <button
              type="button"
              className="links-load-more-btn"
              disabled={listState.loadingMore}
              onClick={() => void linksStore.load(client, query, { append: true })}
            >
              {listState.loadingMore ? <Spinner size="xs" /> : null}
              <span>{listState.loadingMore ? t("links.loadingMore") : t("links.loadMore")}</span>
            </button>
          )}
        </div>
      )}

      {readingItem && connection && (
        <ArticleReaderDialog
          source={{ kind: "message", accountId: readingItem.accountId, messageId: readingItem.messageId }}
          fallbackTitle={readingItem.title}
          fallbackSource={readingItem.accountName ?? readingItem.domain}
          fallbackUrl={readingItem.url}
          connection={connection}
          close={() => setReadingItem(null)}
        />
      )}
    </div>
  );
}
