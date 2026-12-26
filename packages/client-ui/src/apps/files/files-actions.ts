//! File row actions for the Files panel and Workplace view: resolving the
//! media asset behind an indexed file and downloading it through the standard
//! media flow.

import type { NativeWeChatClient } from "@agent-wechat/shared";
import type { Connection } from "../../connection.ts";
import { saveMediaToDisk } from "../../media-download.ts";
import { mediaContentPath } from "../../use-media-stream.ts";
import { archiveFileItem, type ArchiveResult, type FileItem } from "./files-store.ts";

/** The media asset (downloadable copy) behind an indexed file, if any. */
export async function fileAsset(
  connection: Connection,
  accountId: string,
  item: Pick<FileItem, "messageId">,
): Promise<Awaited<ReturnType<NativeWeChatClient["mediaAssets"]>>["items"][number] | null> {
  try {
    const assets = await connection.session.client.mediaAssets(accountId, item.messageId);
    return assets.items.find((asset) => asset.kind === "file") ?? null;
  } catch {
    return null;
  }
}

/** Download the copy of an indexed file to disk (Save dialog on desktop). */
export async function downloadFileItem(connection: Connection, accountId: string, item: FileItem, signal?: AbortSignal): Promise<boolean> {
  const asset = await fileAsset(connection, accountId, item);
  if (!asset) {
    throw new Error("The file copy is unavailable");
  }
  return saveMediaToDisk({
    connection,
    accountId,
    target: { kind: "asset", assetId: asset.id, representation: "original" },
    filename: item.fileName,
    signal,
  });
}

/** Stream the hub copy of an indexed file into the desktop local archive. */
export async function archiveFileItemFromHub(connection: Connection, accountId: string, item: FileItem): Promise<ArchiveResult> {
  const asset = await fileAsset(connection, accountId, item);
  if (!asset) {
    throw new Error("The file copy is unavailable");
  }
  const connectionId = connection.desktopId;
  if (!connectionId) {
    throw new Error("Archiving requires the desktop app");
  }
  const contentPath = mediaContentPath(accountId, {
    kind: "asset",
    assetId: asset.id,
    representation: "original",
  });
  return archiveFileItem(connectionId, contentPath, accountId, item.fileName);
}
