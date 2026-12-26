import { useEffect, useRef, useState } from "react";
import { appsClient } from "../apps/client.ts";
import { fetchWorkplaceHits } from "./omni-workplace-fetch.ts";
import type { LocalHit, OmniScope } from "./omni-search-types.ts";
import { LOCAL_SEARCH_DEBOUNCE_MS } from "./omni-search-types.ts";

export type WorkplaceSearchState = {
  hits: LocalHit[];
  loading: boolean;
};

/**
 * Progressive Workplace search backed by `apps-service`. Unlike the daemon
 * backed local search, every source here is queried in parallel and fails soft,
 * so an unavailable `apps-service` (or a source not yet migrated) simply yields
 * an empty section. Only fetches in `workplace` or `all` scopes.
 */
export function useOmniWorkplaceSearch({
  serverId,
  accountId,
  query,
  scope,
}: {
  serverId: string;
  accountId: string;
  query: string;
  scope: OmniScope;
}): WorkplaceSearchState {
  const search = query.trim();
  const active = scope === "workplace" || scope === "all";
  const [hits, setHits] = useState<LocalHit[]>([]);
  const [loading, setLoading] = useState(false);
  const requestIdRef = useRef(0);

  useEffect(() => {
    const shouldFetch = active && Boolean(serverId && accountId) && (scope === "workplace" || search.length > 0);
    if (!shouldFetch) {
      requestIdRef.current += 1;
      setHits([]);
      setLoading(false);
      return;
    }
    const requestId = ++requestIdRef.current;
    setLoading(true);
    let cancelled = false;
    const timer = setTimeout(() => {
      fetchWorkplaceHits(appsClient, serverId, accountId, search)
        .then((rows) => {
          if (!cancelled && requestId === requestIdRef.current) setHits(rows);
        })
        .catch(() => {
          if (!cancelled && requestId === requestIdRef.current) setHits([]);
        })
        .finally(() => {
          if (!cancelled && requestId === requestIdRef.current) setLoading(false);
        });
    }, LOCAL_SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [active, serverId, accountId, search, scope]);

  return { hits, loading };
}
