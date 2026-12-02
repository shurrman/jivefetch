import type { ComponentUpdate, UpdateComponent } from "./types";

type Confirm = (message: string, title: string) => Promise<boolean>;

interface ApplicationUpdateMessages {
  question: string;
  title: string;
}

interface EngineUpdateMessages {
  question: string;
  title: string;
  restartQuestion: string;
  restartTitle: string;
}

export async function confirmApplicationUpdate(
  update: ComponentUpdate,
  confirm: Confirm,
  openRelease: (version: string) => Promise<void>,
  messages: ApplicationUpdateMessages,
): Promise<boolean> {
  if (update.component !== "jiveFetch" || update.state !== "available" || !update.latestVersion) {
    return false;
  }
  if (!(await confirm(messages.question, messages.title))) return false;
  await openRelease(update.latestVersion);
  return true;
}

export async function confirmEngineUpdate(
  update: ComponentUpdate,
  confirm: Confirm,
  install: (component: UpdateComponent) => Promise<ComponentUpdate>,
  restart: () => Promise<void>,
  messages: EngineUpdateMessages,
): Promise<ComponentUpdate | null> {
  if (
    update.component === "jiveFetch"
    || update.state !== "available"
    || !update.canAutoUpdate
    || !(await confirm(messages.question, messages.title))
  ) {
    return null;
  }
  const installed = await install(update.component);
  if (await confirm(messages.restartQuestion, messages.restartTitle)) {
    await restart();
  }
  return installed;
}
