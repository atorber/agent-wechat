import { useEffect, useMemo, useState } from "react";
import { BadgeCheck, Sparkles, Trash, UserRound } from "lucide-react";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import type { AppChatBridge, AppScope } from "../types.ts";
import { contextStore, type ResolvedMemberPersona, type SoulDraft, type SoulInput, type WorkCircleKind } from "./context-store.ts";

export type SoulEditorProps = {
  scope: AppScope;
  client: AppsClient;
  chatBridge?: AppChatBridge;
  isGroup: boolean;
  kind: WorkCircleKind;
  profile: {
    relationship: string;
    attitudeAndStyle: string;
    myRole: string;
    aiGuidance: string;
  } | null;
  groupMembers: ResolvedMemberPersona[];
  onSaved: () => void;
};

type MemberDraft = {
  memberId: string;
  displayName: string;
  roleTag: string;
  personaNote: string;
};

/** The Contact / Group Soul editor, with an AI draft preview before any save. */
export function SoulEditor({ scope, client, chatBridge, isGroup, kind, profile, groupMembers, onSaved }: SoulEditorProps) {
  const [relationship, setRelationship] = useState(profile?.relationship ?? "");
  const [attitudeAndStyle, setAttitudeAndStyle] = useState(profile?.attitudeAndStyle ?? "");
  const [myRole, setMyRole] = useState(profile?.myRole ?? "");
  const [aiGuidance, setAiGuidance] = useState(profile?.aiGuidance ?? "");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [drafting, setDrafting] = useState(false);
  const [draft, setDraft] = useState<SoulDraft | null>(null);
  const [memberDrafts, setMemberDrafts] = useState<Record<string, MemberDraft>>({});

  // Keep the fields in step when the panel reloads a different chat.
  useEffect(() => {
    setRelationship(profile?.relationship ?? "");
    setAttitudeAndStyle(profile?.attitudeAndStyle ?? "");
    setMyRole(profile?.myRole ?? "");
    setAiGuidance(profile?.aiGuidance ?? "");
    setDraft(null);
    setMemberDrafts({});
  }, [profile]);

  const participants = useMemo(() => chatBridge?.getThreadParticipants?.() ?? [], [chatBridge]);

  const saveProfile = () => {
    if (saving) return;
    setSaving(true);
    setError(null);
    const input: SoulInput = {
      kind,
      relationship: relationship.trim(),
      attitudeAndStyle: attitudeAndStyle.trim(),
      myRole: myRole.trim(),
      aiGuidance: aiGuidance.trim(),
    };
    void contextStore
      .saveSoul(client, scope, input)
      .then(() => onSaved())
      .catch((err) => setError(err instanceof Error ? err.message : t("context.saveFailed")))
      .finally(() => setSaving(false));
  };

  const applyDraft = () => {
    if (!draft) return;
    setRelationship(draft.relationship);
    setAttitudeAndStyle(draft.attitudeAndStyle);
    setMyRole(draft.myRole);
    setAiGuidance(draft.aiGuidance);
    const next: Record<string, MemberDraft> = {};
    for (const member of draft.suggestedMembers) {
      const displayName = member.displayName.trim();
      const memberId = member.memberId?.trim() ?? "";
      const matched =
        (memberId ? participants.find((p) => p.id === memberId) : undefined) ??
        (displayName ? participants.find((p) => p.name.trim().toLowerCase() === displayName.toLowerCase()) : undefined);
      const id = matched?.id || memberId || displayName;
      if (!id) continue;
      next[id] = {
        memberId: id,
        displayName: member.displayName || matched?.name || id,
        roleTag: member.roleTag,
        personaNote: member.personaNote,
      };
    }
    setMemberDrafts(next);
  };

  const requestDraft = () => {
    if (drafting) return;
    setDrafting(true);
    setError(null);
    const messages = chatBridge?.getRecentMessages(60) ?? [];
    void contextStore
      .draftSoul(client, scope, {
        kind,
        chatName: "",
        messages,
        currentSoul: { kind, relationship, attitudeAndStyle, myRole, aiGuidance },
      })
      .then((result) => setDraft(result))
      .catch((err) => setError(err instanceof Error ? err.message : t("context.draftFailed")))
      .finally(() => setDrafting(false));
  };

  return (
    <div className="soul-editor">
      <div className="soul-fields">
        <label className="soul-field">
          <span>{t("context.fieldRelationship")}</span>
          <textarea value={relationship} onChange={(event) => setRelationship(event.target.value)} />
        </label>
        <label className="soul-field">
          <span>{t("context.fieldAttitude")}</span>
          <textarea value={attitudeAndStyle} onChange={(event) => setAttitudeAndStyle(event.target.value)} />
        </label>
        <label className="soul-field">
          <span>{t("context.fieldMyRole")}</span>
          <textarea value={myRole} onChange={(event) => setMyRole(event.target.value)} />
        </label>
        <label className="soul-field">
          <span>{t("context.fieldGuidance")}</span>
          <textarea value={aiGuidance} onChange={(event) => setAiGuidance(event.target.value)} />
        </label>
      </div>

      {isGroup && (
        <MemberTagger
          groupMembers={groupMembers}
          participants={participants}
          memberDrafts={memberDrafts}
          setMemberDrafts={setMemberDrafts}
          client={client}
          scope={scope}
          onSaved={onSaved}
          onError={setError}
        />
      )}

      {error && (
        <div className="context-inline-error" role="alert">
          <span>{error}</span>
        </div>
      )}

      {draft && (
        <div className="soul-draft-preview" role="status">
          <div className="soul-draft-preview-head">
            <BadgeCheck size={14} strokeWidth={1.9} aria-hidden="true" />
            <span>{t("context.draftPreviewTitle")}</span>
          </div>
          <p>{t("context.draftPreviewHint")}</p>
          <div className="soul-draft-actions">
            <button type="button" className="context-btn" onClick={applyDraft}>
              {t("context.applyDraft")}
            </button>
            <button type="button" className="context-btn context-btn-ghost" onClick={() => setDraft(null)}>
              {t("context.discardDraft")}
            </button>
          </div>
        </div>
      )}

      <div className="soul-editor-actions">
        <button type="button" className="context-btn context-btn-ghost" disabled={drafting} onClick={requestDraft}>
          {drafting ? <Spinner size="xs" /> : <Sparkles size={14} strokeWidth={1.9} aria-hidden="true" />}
          <span>{t("context.draftSoul")}</span>
        </button>
        <button type="button" className="context-btn" disabled={saving} onClick={saveProfile}>
          {t("context.saveSoul")}
        </button>
      </div>
    </div>
  );
}

function MemberTagger({
  groupMembers,
  participants,
  memberDrafts,
  setMemberDrafts,
  client,
  scope,
  onSaved,
  onError,
}: {
  groupMembers: ResolvedMemberPersona[];
  participants: { id: string; name: string; messageCount: number }[];
  memberDrafts: Record<string, MemberDraft>;
  setMemberDrafts: (next: Record<string, MemberDraft>) => void;
  client: AppsClient;
  scope: AppScope;
  onSaved: () => void;
  onError: (message: string | null) => void;
}) {
  const savedById = new Map(groupMembers.map((member) => [member.memberId, member]));
  // Active speakers first, then saved members, then AI-drafted members not yet matched.
  const rows = [
    ...participants.map((participant) => ({ id: participant.id, name: participant.name })),
    ...groupMembers
      .map((member) => ({ id: member.memberId, name: member.displayName }))
      .filter((row) => !participants.some((participant) => participant.id === row.id)),
    ...Object.values(memberDrafts)
      .map((member) => ({ id: member.memberId, name: member.displayName }))
      .filter((row) => !participants.some((participant) => participant.id === row.id) && !groupMembers.some((member) => member.memberId === row.id)),
  ].filter((row, index, all) => all.findIndex((other) => other.id === row.id) === index);

  const valueFor = (id: string, name: string): MemberDraft => {
    const saved = savedById.get(id);
    return (
      memberDrafts[id] ?? {
        memberId: id,
        displayName: saved?.displayName || name,
        roleTag: saved?.roleTag ?? "",
        personaNote: saved?.personaNote ?? "",
      }
    );
  };

  const update = (id: string, patch: Partial<MemberDraft>) => {
    setMemberDrafts({ ...memberDrafts, [id]: { ...valueFor(id, ""), ...patch } });
  };

  const saveMember = (id: string, name: string) => {
    const value = valueFor(id, name);
    void contextStore
      .saveMember(client, scope, id, {
        displayName: value.displayName,
        roleTag: value.roleTag,
        personaNote: value.personaNote,
      })
      .then(() => onSaved())
      .catch((err) => onError(err instanceof Error ? err.message : t("context.saveFailed")));
  };

  const removeMember = (id: string) => {
    void contextStore
      .removeMember(client, scope, id)
      .then(() => onSaved())
      .catch((err) => onError(err instanceof Error ? err.message : t("context.saveFailed")));
  };

  if (rows.length === 0) {
    return <p className="soul-members-empty">{t("context.membersEmpty")}</p>;
  }

  return (
    <div className="soul-members">
      <div className="soul-members-head">
        <UserRound size={14} strokeWidth={1.9} aria-hidden="true" />
        <span>{t("context.membersTitle")}</span>
      </div>
      {rows.map((row) => {
        const saved = savedById.get(row.id);
        const inherited = saved?.inheritedRelationship || saved?.inheritedAttitudeAndStyle;
        const draft = memberDrafts[row.id];
        const roleTag = valueFor(row.id, row.name).roleTag.trim();
        return (
          <div key={row.id} className="soul-member-row">
            <div className="soul-member-name">
              <span>{saved?.displayName || draft?.displayName || row.name}</span>
              {inherited && (
                <span className="soul-member-inherited" title={t("context.inheritedBadgeTitle")}>
                  <BadgeCheck size={12} strokeWidth={2} aria-hidden="true" />
                  {t("context.inheritedBadge")}
                </span>
              )}
            </div>
            <input
              type="text"
              className="soul-member-role"
              placeholder={t("context.memberRolePlaceholder")}
              aria-label={t("context.memberRolePlaceholder")}
              value={valueFor(row.id, row.name).roleTag}
              onChange={(event) => update(row.id, { roleTag: event.target.value })}
            />
            <input
              type="text"
              className="soul-member-note"
              placeholder={t("context.memberNotePlaceholder")}
              aria-label={t("context.memberNotePlaceholder")}
              value={valueFor(row.id, row.name).personaNote}
              onChange={(event) => update(row.id, { personaNote: event.target.value })}
            />
            <button type="button" className="context-btn context-btn-small" disabled={!roleTag} onClick={() => saveMember(row.id, row.name)}>
              {t("context.tagMember")}
            </button>
            {saved && (
              <IconButton size="xs" label={t("context.untagMember")} onClick={() => removeMember(row.id)}>
                <Trash size={14} strokeWidth={1.8} />
              </IconButton>
            )}
          </div>
        );
      })}
    </div>
  );
}
