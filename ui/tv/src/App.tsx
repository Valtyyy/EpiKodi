import { useState } from "react";
import { TvApiProvider, type SettingsSnapshot, type TvApiClient } from "@om/shared";
import { useSettings } from "./api/settings";
import { createTauriApiClient } from "./api/tauri";
import { AnnouncerProvider } from "./components";
import { formatError } from "./format";
import { TvInput } from "./input/TvInput";
import { SettingsScreen } from "./settings/SettingsScreen";
import { FIRST_RUN_KEY } from "./wizard/constants";
import { FirstRunWizard } from "./wizard/FirstRunWizard";

const tauriClient = createTauriApiClient();

function needsWizard(snapshot: SettingsSnapshot): boolean {
  const entry = snapshot.entries.find((e) => e.descriptor.key === FIRST_RUN_KEY);
  return entry?.value.type === "bool" && !entry.value.value;
}

function Root() {
  const { data: snapshot, error } = useSettings();
  const [wizardDone, setWizardDone] = useState(false);

  if (error) {
    return (
      <main className="p-8">
        <p role="alert" className="text-tv-md text-danger">
          {formatError(error)}
        </p>
      </main>
    );
  }
  if (!snapshot) {
    return (
      <main className="p-8">
        <p role="status" className="text-tv-md text-content-muted">
          Chargement…
        </p>
      </main>
    );
  }
  if (needsWizard(snapshot) && !wizardDone) {
    return <FirstRunWizard secrets={snapshot.secrets} onDone={() => setWizardDone(true)} />;
  }
  return <SettingsScreen />;
}

function App({ client = tauriClient }: { client?: TvApiClient }) {
  return (
    <TvApiProvider client={client}>
      <TvInput>
        <AnnouncerProvider>
          <Root />
        </AnnouncerProvider>
      </TvInput>
    </TvApiProvider>
  );
}

export default App;
