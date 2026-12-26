import { isLinkCardMessage, WECHAT_MESSAGE_TYPE, type NativeMessage } from "@agent-wechat/shared";

export type LinkSourceKind = "wechat_article" | "online_doc" | "web_link";

/** Link payload sent to `POST /v1/apps/indexer/ingest`. */
export type ExtractedLinkRecord = {
  threadId: string;
  messageId: string;
  url: string;
  sourceKind?: LinkSourceKind;
  title: string;
  description?: string;
  accountName?: string;
  senderId?: string;
  senderName?: string;
  messageAt: number;
  isRecalled: boolean;
};

const MAX_URL_LENGTH = 2048;

// Match http(s) URLs in plain text, stopping before whitespace, quotes, angle brackets,
// and full-width/CJK punctuation so adjacent Chinese prose does not bleed into the URL.
const URL_PATTERN = /https?:\/\/[^\s<>"'`\u3000-\u303f\uff00-\uffef\u4e00-\u9fff]+/gi;

const TRAILING_PUNCTUATION = /[.,;:!?~'"`\\，。、；：！？）》】」』〉…—·]+$/;
const STATIC_IMAGE_PATH = /\.(png|jpe?g|gif|webp)$/i;
const DOC_QUERY_KEYS = new Set(["doc", "document", "docid", "page", "article", "wiki", "fileid", "node"]);
const LOCAL_HOSTS = new Set(["localhost", "127.0.0.1", "0.0.0.0", "::1", "[::1]"]);

/** Converts a message `createdAt` string to epoch milliseconds. */
export function parseMessageTimestamp(value: string | null | undefined): number {
  if (!value) return 0;
  const trimmed = value.trim();
  if (/^\d+$/.test(trimmed)) {
    const parsed = Number(trimmed);
    return Number.isFinite(parsed) ? parsed : 0;
  }
  const parsed = Date.parse(trimmed);
  return Number.isFinite(parsed) ? parsed : 0;
}

function countChar(text: string, ch: string): number {
  let count = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === ch) count += 1;
  }
  return count;
}

/**
 * Trims trailing ASCII/CJK punctuation and unmatched closing brackets from an
 * extracted plain-text URL while keeping balanced parentheses such as Wikipedia links.
 */
export function trimUrlTrailingPunctuation(raw: string): string {
  let value = raw.trim();
  while (value.length > 0) {
    const stripped = value.replace(TRAILING_PUNCTUATION, "");
    if (stripped !== value) {
      value = stripped;
      continue;
    }
    const last = value[value.length - 1];
    if (last === ")" && countChar(value, ")") > countChar(value, "(")) {
      value = value.slice(0, -1);
      continue;
    }
    if (last === "]" && countChar(value, "]") > countChar(value, "[")) {
      value = value.slice(0, -1);
      continue;
    }
    if (last === "}" && countChar(value, "}") > countChar(value, "{")) {
      value = value.slice(0, -1);
      continue;
    }
    break;
  }
  return value;
}

function hasDocumentParams(url: URL): boolean {
  for (const key of url.searchParams.keys()) {
    if (DOC_QUERY_KEYS.has(key.toLowerCase())) return true;
  }
  return false;
}

/** Validates whether a plain-text URL should be indexed (filters noise, static images, localhost, oversize). */
export function isIndexableTextUrl(raw: string): boolean {
  if (!raw || raw.length > MAX_URL_LENGTH) return false;
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    return false;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
  if (parsed.username || parsed.password) return false;

  const host = parsed.hostname.toLowerCase();
  if (!host || LOCAL_HOSTS.has(host)) return false;

  if (STATIC_IMAGE_PATH.test(parsed.pathname) && !hasDocumentParams(parsed)) {
    return false;
  }
  return true;
}

function isValidCardUrl(raw: string): boolean {
  if (!raw || raw.length > MAX_URL_LENGTH) return false;
  try {
    const parsed = new URL(raw);
    return (parsed.protocol === "http:" || parsed.protocol === "https:") && !parsed.username && !parsed.password;
  } catch {
    return false;
  }
}

export type ExtractLinksOptions = {
  senderName?: string;
};

/**
 * Extracts indexable links from a single WeChat message:
 * - Shared link/video-link cards via `isLinkCardMessage`
 * - Plain-text `http(s)://` URLs from `WECHAT_MESSAGE_TYPE.TEXT` messages
 */
export function extractLinksFromMessage(message: NativeMessage, options: ExtractLinksOptions = {}): ExtractedLinkRecord[] {
  if (message.recall) return [];

  const messageAt = parseMessageTimestamp(message.createdAt);
  const senderId = message.senderId ?? undefined;
  const senderName = options.senderName?.trim() || undefined;

  if (isLinkCardMessage(message) && message.link?.url) {
    const url = message.link.url.trim();
    if (!isValidCardUrl(url)) return [];
    const title = message.link.title?.trim() ?? "";
    const description = message.link.description?.trim() || undefined;
    const accountName = message.link.sourceName?.trim() || undefined;
    return [
      {
        threadId: message.threadId,
        messageId: message.id,
        url,
        title,
        ...(description ? { description } : {}),
        ...(accountName ? { accountName } : {}),
        ...(senderId ? { senderId } : {}),
        ...(senderName ? { senderName } : {}),
        messageAt,
        isRecalled: false,
      },
    ];
  }

  if (message.type !== WECHAT_MESSAGE_TYPE.TEXT || typeof message.body !== "string" || !message.body.includes("http")) {
    return [];
  }

  const seen = new Set<string>();
  const out: ExtractedLinkRecord[] = [];
  for (const match of message.body.matchAll(URL_PATTERN)) {
    const candidate = trimUrlTrailingPunctuation(match[0]);
    if (!isIndexableTextUrl(candidate) || seen.has(candidate)) continue;
    seen.add(candidate);
    out.push({
      threadId: message.threadId,
      messageId: message.id,
      url: candidate,
      title: "",
      ...(senderId ? { senderId } : {}),
      ...(senderName ? { senderName } : {}),
      messageAt,
      isRecalled: false,
    });
  }
  return out;
}
