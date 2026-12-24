import { useCallback, useEffect, useRef, useState } from "react";
import { t } from "../../i18n.ts";

/** How long an action notice stays on screen. */
const NOTICE_MS = 2000;

/**
 * The notice a reply card's actions show, and the clipboard copy that reports
 * through it. A notice clears itself; its timer is cleared before the next notice
 * and when the card unmounts.
 */
export function useActionNotice(text: string) {
  const [notice, setNotice] = useState<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const showNotice = useCallback((message: string) => {
    setNotice(message);
    if (timerRef.current !== null) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      setNotice((current) => (current === message ? null : current));
    }, NOTICE_MS);
  }, []);

  useEffect(
    () => () => {
      if (timerRef.current !== null) clearTimeout(timerRef.current);
    },
    [],
  );

  const copy = useCallback(() => {
    const clipboard = navigator.clipboard;
    if (!clipboard) {
      showNotice(t("assistant.copyFailed"));
      return;
    }
    void clipboard.writeText(text).then(
      () => showNotice(t("assistant.copied")),
      () => showNotice(t("assistant.copyFailed")),
    );
  }, [showNotice, text]);

  return { notice, showNotice, copy };
}
