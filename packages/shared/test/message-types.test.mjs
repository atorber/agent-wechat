import test from "node:test";
import assert from "node:assert/strict";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, isFavoritableMessage, isFileMessage, isLinkCardMessage } from "../src/message-types.ts";

const base = {
  type: WECHAT_MESSAGE_TYPE.TEXT,
  appMessageType: null,
  body: "Saved note",
  recall: null,
  serverId: "9007199254740993001",
};

test("isFavoritableMessage accepts the 5 supported message kinds with a positive server ID", () => {
  assert.equal(isFavoritableMessage(base), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.IMAGE, body: null }), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.VIDEO, body: null }), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.LOCATION, body: null }), true);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK, body: null }), true);
});

test("isFavoritableMessage rejects recalled, unsent, empty-text and unsupported messages", () => {
  assert.equal(isFavoritableMessage({ ...base, recall: { recalledAt: "1700000100" } }), false);
  assert.equal(isFavoritableMessage({ ...base, serverId: null }), false);
  assert.equal(isFavoritableMessage({ ...base, serverId: "0" }), false);
  assert.equal(isFavoritableMessage({ ...base, serverId: "local-1" }), false);
  assert.equal(isFavoritableMessage({ ...base, body: "" }), false);
  assert.equal(isFavoritableMessage({ ...base, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.SHORT_VIDEO, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.VOICE, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.STICKER, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY, body: "hi" }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.PAT, body: null }), false);
  assert.equal(isFavoritableMessage({ ...base, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "sys" }), false);
});

test("isFileMessage matches non-recalled file and file-variant app messages only", () => {
  assert.equal(isFileMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE, recall: null }), true);
  assert.equal(isFileMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE_VARIANT, recall: null }), true);
  assert.equal(isFileMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE, recall: { recalledAt: "1700000100" } }), false);
  assert.equal(isFileMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE, recall: null }), false);
  assert.equal(isFileMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK, recall: null }), false);
  assert.equal(isFileMessage({ type: WECHAT_MESSAGE_TYPE.IMAGE, appMessageType: null, recall: null }), false);
});

test("isLinkCardMessage matches non-recalled link cards, video links, and messages carrying link metadata", () => {
  const sampleLink = { title: "Example", url: "https://example.com" };
  assert.equal(isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK, link: null, recall: null }), true);
  assert.equal(isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.VIDEO_LINK, link: null, recall: null }), true);
  assert.equal(isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.MUSIC, link: sampleLink, recall: null }), true);
  assert.equal(isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.TEXT, appMessageType: null, link: sampleLink, recall: null }), true);
  assert.equal(
    isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK, link: sampleLink, recall: { recalledAt: "1700000100" } }),
    false,
  );
  assert.equal(isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.FILE, link: null, recall: null }), false);
  assert.equal(isLinkCardMessage({ type: WECHAT_MESSAGE_TYPE.TEXT, appMessageType: null, link: null, recall: null }), false);
});
