import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTvApi, type SourceView } from "@om/shared";

// One cached list for the Sources screen and the wizard step.
const SOURCES_KEY = ["sources"] as const;

const byName = (a: SourceView, b: SourceView) =>
  a.name.localeCompare(b.name) || a.id.localeCompare(b.id);

/**
 * The sources with their health. The list is fetched once; health changes then arrive as
 * `source_health` events from the registry and are written into the cached list.
 */
export function useSources() {
  const api = useTvApi();
  const cache = useQueryClient();
  useEffect(
    () =>
      api.onUiEvent((event) => {
        if (event.type !== "source_health") return;
        cache.setQueryData<SourceView[]>(SOURCES_KEY, (list) =>
          list?.map((s) => (s.id === event.source_id ? { ...s, health: event.health } : s)),
        );
      }),
    [api, cache],
  );
  return useQuery({ queryKey: SOURCES_KEY, queryFn: () => api.listSources() });
}

/**
 * Writes a saved source into the cached list. Saving deliberately skips `useMutation`:
 * its variables would keep the typed password in the mutation cache (C7).
 */
export function useStoreSource() {
  const cache = useQueryClient();
  return (view: SourceView) =>
    cache.setQueryData<SourceView[]>(SOURCES_KEY, (list = []) =>
      [...list.filter((s) => s.id !== view.id), view].sort(byName),
    );
}

export function useRescanSource() {
  const api = useTvApi();
  const cache = useQueryClient();
  return useMutation({
    mutationFn: (sourceId: string) => api.rescanSource(sourceId),
    // The date of the last complete scan moved.
    onSettled: () => cache.invalidateQueries({ queryKey: SOURCES_KEY }),
  });
}

export function useDeleteSource() {
  const api = useTvApi();
  const cache = useQueryClient();
  return useMutation({
    mutationFn: (sourceId: string) => api.deleteSource(sourceId),
    onSuccess: (_, sourceId) =>
      cache.setQueryData<SourceView[]>(SOURCES_KEY, (list) =>
        list?.filter((s) => s.id !== sourceId),
      ),
  });
}
