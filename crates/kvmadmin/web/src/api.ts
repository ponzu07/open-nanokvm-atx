import i18n from './i18n.ts';

export type Session = { first: boolean; user: { id: number; name: string } | null };

export type DeviceForm = { address: string; name: string; mac: string; remark: string };
export type Device = DeviceForm & {
  id: number;
  source: 'manual' | 'discovered';
  /** takenは、このアドレスで別の機器が答えている */
  status: 'checking' | 'online' | 'offline' | 'taken';
  scheme: 'http' | 'https';
  last_seen: string | null;
};

export type UserForm = { name: string; password: string; phone: string; email: string };
export type User = Omit<UserForm, 'password'> & { id: number; created: string };

/** サーバーが断った。理由の文は、localesのerrorsにある。 */
export class Refusal extends Error {
  constructor(
    readonly reason: string,
    readonly status: number,
    readonly seconds: number
  ) {
    super(reason);
  }
}

export function errorText(error: unknown): string {
  if (!(error instanceof Refusal)) return i18n.t('errors.network');
  return i18n.t([`errors.${error.reason}`, 'errors.unexpected'], {
    status: error.status,
    minutes: Math.ceil(error.seconds / 60)
  });
}

async function call<T>(method: string, path: string, body?: object): Promise<T> {
  const response = await fetch(`/api/${path}`, {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body && JSON.stringify(body),
    // 電源が切れた本体からは、エラーも返ってこない。サーバーは30秒で打ち切る
    signal: AbortSignal.timeout(40000)
  });
  if (response.ok) return response.status === 204 ? (undefined as T) : response.json();
  // ログインの期限が切れた。読み直すまでの間、前の画面にエラーを出さない
  if (response.status === 401 && path !== 'login') {
    window.location.reload();
    return new Promise(() => {});
  }
  // 途中にあるプロキシも断ることがあり、そのときは理由の言葉がない
  const { error } = await response.json().catch(() => ({}));
  throw new Refusal(error, response.status, Number(response.headers.get('Retry-After')));
}

export const getSession = () => call<Session>('GET', 'session');
export const login = (name: string, password: string, new_password?: string) =>
  call<void>('POST', 'login', { name, password, new_password });
export const logout = () => call<void>('POST', 'logout');

export const getDevices = () => call<Device[]>('GET', 'devices');
export const addDevice = (form: DeviceForm) => call<void>('POST', 'devices', form);
export const editDevice = (id: number, form: DeviceForm) =>
  call<void>('PUT', `devices/${id}`, form);
export const deleteDevice = (id: number) => call<void>('DELETE', `devices/${id}`);
export const checkDevices = () => call<void>('POST', 'check');
export const discoverDevices = () => call<{ found: number; added: number }>('POST', 'discover');

export const getUsers = () => call<User[]>('GET', 'users');
export const addUser = (form: UserForm) => call<void>('POST', 'users', form);
export const editUser = (id: number, form: UserForm) => call<void>('PUT', `users/${id}`, form);
export const deleteUser = (id: number) => call<void>('DELETE', `users/${id}`);
