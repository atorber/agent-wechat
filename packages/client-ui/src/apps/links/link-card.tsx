import { useEffect, useRef, useState } from "react";
import {
  BookOpen,
  Check,
  CheckCircle2,
  Circle,
  Copy,
  CornerUpLeft,
  ExternalLink,
  FileText,
  Globe,
  MessageCircleMore,
  Plus,
  Sparkles,
  Star,
} from "lucide-react";
import { webAddress } from "../../article-markdown.ts";
import { emojiText } from "../../emoji-text.ts";
import { formatLocale, t } from "../../i18n.ts";
import { CloseButton, IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { LinkSourceKind } from "./extract-links.ts";
import type { LinkItem } from "./links-store.ts";

export type LinkCardProps = {
  item: LinkItem;
  compact?: boolean;
  threadLabel?: string;
  canReadArticle: boolean;
  summarizing: boolean;
  summaryError?: string;
  onReadArticle: (item: LinkItem) => void;
  onToggleRead: (item: LinkItem) => void;
  onToggleStar: (item: LinkItem) => void;
  onUpdateTags: (item: LinkItem, nextTags: string[]) => void;
  onSummarize: (item: LinkItem) => void;
  onSelectTag?: (tag: string) => void;
  onOpenChat?: (threadId: string) => void;
  onJumpToMessage?: (threadId: string, messageId: string) => void;
};

function kindLabel(kind: LinkSourceKind): string {
  switch (kind) {
    case "wechat_article":
      return t("links.kindArticle");
    case "online_doc":
      return t("links.kindDoc");
    case "web_link":
      return t("links.kindWeb");
  }
}

function KindIcon({ kind }: { kind: LinkSourceKind }) {
  switch (kind) {
    case "wechat_article":
      return <BookOpen size={12} strokeWidth={1.9} aria-hidden="true" />;
    case "online_doc":
      return <FileText size={12} strokeWidth={1.9} aria-hidden="true" />;
    case "web_link":
      return <Globe size={12} strokeWidth={1.9} aria-hidden="true" />;
  }
}

function formatLinkTime(timestamp: number): string {
  if (!timestamp) return "";
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleString(formatLocale(), { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

/** Shared card rendering for a collected link in both the side panel and Workplace view. */
export function LinkCard({
  item,
  compact = false,
  threadLabel,
  canReadArticle,
  summarizing,
  summaryError,
  onReadArticle,
  onToggleRead,
  onToggleStar,
  onUpdateTags,
  onSummarize,
  onSelectTag,
  onOpenChat,
  onJumpToMessage,
}: LinkCardProps) {
  const [copied, setCopied] = useState(false);
  const [addingTag, setAddingTag] = useState(false);
  const [tagDraft, setTagDraft] = useState("");
  const tagInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (addingTag) {
      tagInputRef.current?.focus();
    }
  }, [addingTag]);

  const safeHref = webAddress(item.url) ?? webAddress(item.normalizedUrl);
  const displayTitle = item.title.trim() || item.domain || item.normalizedUrl;
  const formattedTime = formatLinkTime(item.messageAt);
  const canOpenReader = item.sourceKind === "wechat_article" && canReadArticle;

  const copyUrl = () => {
    const target = safeHref ?? item.url;
    if (!target) return;
    void navigator.clipboard
      ?.writeText(target)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1600);
      })
      .catch(() => {});
  };

  const commitTag = () => {
    const next = tagDraft.trim();
    setAddingTag(false);
    setTagDraft("");
    if (!next || item.tags.includes(next)) return;
    onUpdateTags(item, [...item.tags, next]);
  };

  const removeTag = (tag: string) => {
    onUpdateTags(
      item,
      item.tags.filter((existing) => existing !== tag),
    );
  };

  return (
    <article className={`links-card${item.isRead ? " is-read" : " is-unread"}${compact ? " compact" : ""}`}>
      <div className="links-card-top">
        <span className={`links-kind-badge links-kind-${item.sourceKind}`}>
          <KindIcon kind={item.sourceKind} />
          <span>{kindLabel(item.sourceKind)}</span>
        </span>
        {item.domain && <span className="links-card-domain">{item.domain}</span>}
        {!item.isRead && <span className="links-unread-dot" role="img" aria-label={t("links.unreadBadge")} />}
        {formattedTime && <time className="links-card-time">{formattedTime}</time>}
      </div>

      <div className="links-card-main">
        {canOpenReader ? (
          <button type="button" className="links-card-title-btn" onClick={() => onReadArticle(item)}>
            {emojiText(displayTitle)}
          </button>
        ) : safeHref ? (
          <a
            className="links-card-title-link"
            href={safeHref}
            target="_blank"
            rel="noopener noreferrer"
            onClick={() => {
              if (!item.isRead) onToggleRead(item);
            }}
          >
            {emojiText(displayTitle)}
          </a>
        ) : (
          <span className="links-card-title-text">{emojiText(displayTitle)}</span>
        )}

        {item.description && <p className="links-card-desc">{emojiText(item.description)}</p>}

        {(item.accountName || item.senderName || threadLabel) && (
          <div className="links-card-meta">
            {item.accountName && <span className="links-meta-chip">{emojiText(item.accountName)}</span>}
            {threadLabel && onOpenChat ? (
              <button type="button" className="links-origin-btn" onClick={() => onOpenChat(item.threadId)}>
                <MessageCircleMore size={11} strokeWidth={1.8} aria-hidden="true" />
                <span>{emojiText(threadLabel)}</span>
              </button>
            ) : null}
            {item.senderName && <span className="links-meta-sender">{t("links.sharedBy", { name: emojiText(item.senderName) })}</span>}
          </div>
        )}
      </div>

      <div className="links-tags-row">
        {item.tags.map((tag) => (
          <span key={tag} className="links-tag-pill">
            <button type="button" className="links-tag-filter-btn" onClick={() => onSelectTag?.(tag)}>
              #{emojiText(tag)}
            </button>
            <CloseButton size="2xs" className="links-tag-remove" label={t("links.removeTag", { tag })} onClick={() => removeTag(tag)} />
          </span>
        ))}
        {addingTag ? (
          <form
            className="links-tag-form"
            onSubmit={(event) => {
              event.preventDefault();
              commitTag();
            }}
          >
            <input
              ref={tagInputRef}
              type="text"
              className="links-tag-input"
              value={tagDraft}
              maxLength={40}
              placeholder={t("links.tagPlaceholder")}
              aria-label={t("links.tagPlaceholder")}
              onChange={(event) => setTagDraft(event.target.value)}
              onBlur={commitTag}
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  setAddingTag(false);
                  setTagDraft("");
                }
              }}
            />
          </form>
        ) : (
          <button type="button" className="links-add-tag-btn" onClick={() => setAddingTag(true)}>
            <Plus size={11} strokeWidth={2} aria-hidden="true" />
            <span>{t("links.addTag")}</span>
          </button>
        )}
      </div>

      {item.aiSummary && (
        <div className="links-summary-box">
          <div className="links-summary-head">
            <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
            <span>{t("links.aiSummary")}</span>
          </div>
          <p className="links-summary-text">{emojiText(item.aiSummary)}</p>
        </div>
      )}

      {summaryError && (
        <div className="links-inline-error" role="alert">
          <span>{summaryError}</span>
        </div>
      )}

      <div className="links-card-actions">
        <div className="links-card-actions-left">
          {canOpenReader && (
            <button type="button" className="links-action-pill primary" onClick={() => onReadArticle(item)}>
              <BookOpen size={12} strokeWidth={1.9} aria-hidden="true" />
              <span>{t("articleReader.read")}</span>
            </button>
          )}
          <button type="button" className="links-action-pill" disabled={summarizing} onClick={() => onSummarize(item)}>
            {summarizing ? <Spinner size="xs" /> : <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />}
            <span>{summarizing ? t("links.summarizing") : item.aiSummary ? t("links.regenerateSummary") : t("links.summarize")}</span>
          </button>
        </div>

        <div className="links-card-actions-right">
          <IconButton
            size="xs"
            className={`links-icon-action${item.isStarred ? " active-star" : ""}`}
            label={item.isStarred ? t("links.unstar") : t("links.star")}
            aria-pressed={item.isStarred}
            onClick={() => onToggleStar(item)}
          >
            <Star size={14} strokeWidth={1.8} fill={item.isStarred ? "currentColor" : "none"} />
          </IconButton>
          <IconButton
            size="xs"
            className="links-icon-action"
            label={item.isRead ? t("links.markUnread") : t("links.markRead")}
            aria-pressed={item.isRead}
            onClick={() => onToggleRead(item)}
          >
            {item.isRead ? <CheckCircle2 size={14} strokeWidth={1.8} /> : <Circle size={14} strokeWidth={1.8} />}
          </IconButton>
          <IconButton size="xs" className="links-icon-action" label={copied ? t("messageActions.copied") : t("links.copyLink")} onClick={copyUrl}>
            {copied ? <Check size={14} strokeWidth={2} /> : <Copy size={14} strokeWidth={1.8} />}
          </IconButton>
          {safeHref && (
            <a
              className="links-external-anchor"
              href={safeHref}
              target="_blank"
              rel="noopener noreferrer"
              aria-label={t("links.openExternal")}
              title={t("links.openExternal")}
              onClick={() => {
                if (!item.isRead) onToggleRead(item);
              }}
            >
              <ExternalLink size={14} strokeWidth={1.8} aria-hidden="true" />
            </a>
          )}
          {onJumpToMessage && (
            <IconButton size="xs" className="links-icon-action" label={t("links.jumpToMessage")} onClick={() => onJumpToMessage(item.threadId, item.messageId)}>
              <CornerUpLeft size={14} strokeWidth={1.8} />
            </IconButton>
          )}
        </div>
      </div>
    </article>
  );
}
