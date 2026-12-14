import { api } from './api.js';

export type Model = {
  id: string;
  name: string;
  kind: string;
  devices?: string[];
  languages?: string[];
  installed: boolean;
  installing: boolean;
  in_use: boolean;
  progress: number | null;
  error: string | null;
};

export function isLocalModel(model: Model) {
  return model.kind === 'gguf' || model.kind === 'sherpa';
}

export async function installedModels(): Promise<Model[]> {
  const models: Model[] = await api('/api/models');
  // Only older catalogs omit devices. An empty list explicitly rules the model out.
  return models.filter(m => m.installed && isLocalModel(m) && m.devices?.length !== 0);
}
