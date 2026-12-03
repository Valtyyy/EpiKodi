import { createContext, useContext, useState, type ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AppError } from "../index";
import type { ApiClient, TvApiClient } from "./client";

declare module "@tanstack/react-query" {
  // Every client rejects with an `AppError`, so `query.error` is typed accordingly.
  interface Register {
    defaultError: AppError;
  }
}

const ApiContext = createContext<ApiClient | null>(null);
const TvApiContext = createContext<TvApiClient | null>(null);

// eslint-disable-next-line react-refresh/only-export-components -- factory colocated with its provider
export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      // A rejection is an `AppError` decided by the backend: asking again gives the same
      // answer, and the default retries would delay the error message by seconds.
      // Settings only change through this client, which writes its replies into the
      // cache: a refetch on focus or remount adds nothing and, if it fails, would turn
      // a working screen into an error page.
      queries: {
        retry: false,
        staleTime: Infinity,
        refetchOnWindowFocus: false,
        refetchOnReconnect: false,
      },
    },
  });
}

export interface ApiProviderProps {
  client: ApiClient;
  /** A fresh cache per provider by default, so tests never share data. */
  queryClient?: QueryClient;
  children: ReactNode;
}

/** Injects the backend client and the data cache, as `State` does on the Rust side. */
export function ApiProvider({ client, queryClient, children }: ApiProviderProps) {
  const [cache] = useState(() => queryClient ?? createQueryClient());
  return (
    <QueryClientProvider client={cache}>
      <ApiContext.Provider value={client}>{children}</ApiContext.Provider>
    </QueryClientProvider>
  );
}

export interface TvApiProviderProps extends ApiProviderProps {
  client: TvApiClient;
}

/** `ApiProvider` that also exposes the TV-only operations to `useTvApi`. */
export function TvApiProvider({ client, ...rest }: TvApiProviderProps) {
  return (
    <TvApiContext.Provider value={client}>
      <ApiProvider client={client} {...rest} />
    </TvApiContext.Provider>
  );
}

/** The client shared by both devices; works under either provider. */
// eslint-disable-next-line react-refresh/only-export-components -- hook colocated with its provider
export function useApi(): ApiClient {
  const client = useContext(ApiContext);
  if (!client) throw new Error("useApi must be used inside <ApiProvider>");
  return client;
}

// eslint-disable-next-line react-refresh/only-export-components -- hook colocated with its provider
export function useTvApi(): TvApiClient {
  const client = useContext(TvApiContext);
  if (!client) throw new Error("useTvApi must be used inside <TvApiProvider>");
  return client;
}
