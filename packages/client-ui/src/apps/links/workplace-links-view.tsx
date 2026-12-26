import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ArrowLeft, Link2, RefreshCw, Search, Star } from "lucide-react";
import { ArticleReaderDialog } from "../../article-reader.tsx";
import { t } from "../../i18n.ts";
import { CloseButton, IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { WorkplaceAppProps } from "../types.ts";
import type { LinkSourceKind } from "./extract-links.ts";
import { LinkCard } from "./link-card.tsx";
import { backfillAccountLinks, LinksLiveIndexer } from "./links-indexer.ts";
import { linksStore, type LinkItem, type LinksQuery } from "./links-store.ts";
import "./links-panel.css";

const SOURCE_FILTERS: ReadonlyArray<{ id: string; value: LinkSourceKind | undefined; label: () => string }> = [
  { id: "all", value: undefined, label: () => t("links.filterAll") },
  { id: "wechat_article", value: "wechat_article", label: () => t("links.kindArticle") },
  { id: "online_doc", value: "online_doc", label: () => t("links.kindDoc") },
  { id: "web_link", value: "web_link", label: () => t("links.kindWeb") },
];

/** Full-page Workplace Links hub aggregating shared articles, docs, and links across all chats. */
export function WorkplaceLinksView({ serverId, accountId, client, connection, resolveThreadName, onBack, onOpenChat, onJumpToMessage }: WorkplaceAppProps) {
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
      filter: {
        sourceKind,
        unreadOnly: unreadOnly || undefined,
        starred: starredOnly || undefined,
        tag: activeTag,
        q: searchText.trim() || undefined,
      },
    }),
    [serverId, accountId, sourceKind, unreadOnly, starredOnly, activeTag, searchText],
  );

  const queryRef = useRef(query);
  queryRef.current = query;

  const snapshot = useSyncExternalStore(linksStore.subscribe, linksStore.snapshot);
  const listState = linksStore.forQuery(snapshot, query);
  const backfill = linksStore.backfillFor(snapshot, serverId, accountId);

  const reload = useCallback(() => {
    void linksStore.load(client, query);
  }, [client, query]);

  useEffect(() => {
    reload();
  }, [reload]);

  useEffect(() => {
    const controller = new AbortController();
    const live = new LinksLiveIndexer({
      appsClient: client,
      session: connection.session,
      serverId,
      accountId,
      onIngested: () => {
        void linksStore.load(client, queryRef.current);
      },
    });
    live.start();

    void backfillAccountLinks({
      appsClient: client,
      hubClient: connection.session.client,
      serverId,
      accountId,
      signal: controller.signal,
      onProgress: (progress) => {
        linksStore.setBackfillProgress(serverId, accountId, progress);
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
  }, [client, connection, serverId, accountId]);

  const availableTags = useMemo(() => {
    const set = new Set<string>();
    if (activeTag) set.add(activeTag);
    for (const item of listState.items) {
      for (const tag of item.tags) set.add(tag);
    }
    return [...set];
  }, [listState.items, activeTag]);

  const handleFullSync = () => {
    void backfillAccountLinks({
      appsClient: client,
      hubClient: connection.session.client,
      serverId,
      accountId,
      force: true,
      onProgress: (progress) => {
        linksStore.setBackfillProgress(serverId, accountId, progress);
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
    void linksStore.summarize(client, item, connection.session.client);
  };

  const progressPct = backfill.totalThreads > 0 ? Math.min(100, Math.round((backfill.completedThreads / backfill.totalThreads) * 100)) : 0;

  return (
    <section className="workplace-links" aria-label={t("sidePanel.apps.links.label")}>
      <div className="workplace-links-header">
        <div className="workplace-links-title-group">
          <IconButton size="sm" label={t("workplace.back")} onClick={onBack}>
            <ArrowLeft size={17} strokeWidth={1.8} />
          </IconButton>
          <span className="workplace-links-badge" aria-hidden="true">
            <Link2 size={18} strokeWidth={1.9} />
          </span>
          <div>
            <h2>{t("sidePanel.apps.links.label")}</h2>
            <p>{t("links.workplaceSubtitle")}</p>
          </div>
        </div>
        <div className="workplace-links-header-actions">
          <button type="button" className="links-sync-all-btn" disabled={backfill.running} onClick={handleFullSync}>
            {backfill.running ? <Spinner size="xs" /> : <RefreshCw size={14} strokeWidth={1.8} aria-hidden="true" />}
            <span>{backfill.running ? t("links.syncingAll") : t("links.syncAll")}</span>
          </button>
        </div>
      </div>

      {backfill.running && (
        <div className="links-progress-card" role="status">
          <div className="links-progress-meta">
            <span>
              {t("links.backfillProgress", {
                completed: backfill.completedThreads,
                total: backfill.totalThreads,
                indexed: backfill.indexedLinks,
              })}
            </span>
            <span>{progressPct}%</span>
          </div>
          <div
            className="links-progress-track"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progressPct}
            aria-label={t("links.syncingAll")}
          >
            <div className="links-progress-fill" style={{ width: `${progressPct}%` }} />
          </div>
        </div>
      )}

      <div className="workplace-links-toolbar">
        <label className="links-search-box workplace-links-search">
          <Search size={15} strokeWidth={1.8} className="links-search-icon" aria-hidden="true" />
          <input
            type="search"
            className="links-search-input"
            value={searchText}
            placeholder={t("links.searchPlaceholder")}
            aria-label={t("links.searchPlaceholder")}
            onChange={(event) => setSearchText(event.target.value)}
          />
        </label>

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

        {availableTags.length > 0 && (
          <div className="links-tag-filter-bar" role="toolbar" aria-label={t("links.tagsLabel")}>
            {availableTags.map((tag) => {
              const selected = activeTag === tag;
              return (
                <span key={tag} className={`links-filter-tag-chip${selected ? " active" : ""}`}>
                  <button type="button" className="links-tag-filter-btn" aria-pressed={selected} onClick={() => setActiveTag(selected ? undefined : tag)}>
                    #{tag}
                  </button>
                  {selected && <CloseButton size="2xs" label={t("links.clearTagFilter")} onClick={() => setActiveTag(undefined)} />}
                </span>
              );
            })}
          </div>
        )}
      </div>

      {(actionError || backfill.error || (listState.error && listState.items.length > 0)) && (
        <div className="links-inline-error" role="alert">
          <span>{actionError || backfill.error || listState.error}</span>
        </div>
      )}

      {listState.status === "loading" && listState.items.length === 0 ? (
        <div className="workplace-empty" role="status">
          <Spinner size="md" />
          <p>{t("links.loading")}</p>
        </div>
      ) : listState.status === "error" && listState.items.length === 0 ? (
        <div className="workplace-empty" role="alert">
          <span className="workplace-empty-icon" aria-hidden="true">
            <Link2 size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("links.loadFailed")}</h3>
          <p>{listState.error || t("links.workplaceEmptyHint")}</p>
          <button type="button" className="workplace-retry-btn" onClick={reload}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("links.retry")}</span>
          </button>
        </div>
      ) : listState.items.length === 0 ? (
        <div className="workplace-empty">
          <span className="workplace-empty-icon" aria-hidden="true">
            <Link2 size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("links.emptyTitle")}</h3>
          <p>{t("links.workplaceEmptyHint")}</p>
        </div>
      ) : (
        <>
          <div className="workplace-links-grid">
            {listState.items.map((item) => (
              <LinkCard
                key={item.id}
                item={item}
                threadLabel={resolveThreadName(item.threadId)}
                canReadArticle
                summarizing={Boolean(snapshot.summarizingIds[item.id])}
                summaryError={snapshot.summaryErrors[item.id]}
                onReadArticle={handleReadArticle}
                onToggleRead={handleToggleRead}
                onToggleStar={handleToggleStar}
                onUpdateTags={handleUpdateTags}
                onSummarize={handleSummarize}
                onSelectTag={(tag) => setActiveTag(tag)}
                onOpenChat={onOpenChat}
                onJumpToMessage={onJumpToMessage}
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
        </>
      )}

      {readingItem && (
        <ArticleReaderDialog
          source={{ kind: "message", accountId: readingItem.accountId, messageId: readingItem.messageId }}
          fallbackTitle={readingItem.title}
          fallbackSource={readingItem.accountName ?? readingItem.domain}
          fallbackUrl={readingItem.url}
          connection={connection}
          close={() => setReadingItem(null)}
        />
      )}
    </section>
  );
}
