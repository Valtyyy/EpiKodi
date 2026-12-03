import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTvApi, type SecretStatus, type SettingsPatch, type SettingsSnapshot } from "@om/shared";

// One cached snapshot for every screen: a change made in one place (wizard, settings
// screen, secret field) is seen at once by all of them.
const SETTINGS_KEY = ["settings"] as const;

export function useSettings() {
  const api = useTvApi();
  return useQuery({ queryKey: SETTINGS_KEY, queryFn: () => api.getSettings() });
}

export function useUpdateSettings() {
  const api = useTvApi();
  const cache = useQueryClient();
  return useMutation({
    // Run one after the other: concurrent replies (quick stepper presses) could land out
    // of order and overwrite a newer snapshot with an older one.
    scope: { id: "settings" },
    mutationFn: (patch: SettingsPatch) => api.updateSettings(patch),
    onSuccess: (snapshot) => cache.setQueryData(SETTINGS_KEY, snapshot),
  });
}

/**
 * Writes a secret's new status into the cached snapshot. Secrets deliberately skip
 * `useMutation`: it keeps its variables in the mutation cache after the call, which
 * would hold the typed value in memory (C7). Only the status is cached.
 */
export function useStoreSecretStatus() {
  const cache = useQueryClient();
  return (status: SecretStatus) =>
    cache.setQueryData<SettingsSnapshot>(
      SETTINGS_KEY,
      (s) => s && { ...s, secrets: s.secrets.map((x) => (x.key === status.key ? status : x)) },
    );
}
