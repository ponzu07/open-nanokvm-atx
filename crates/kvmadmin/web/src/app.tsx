import { useEffect, useState } from 'react';
import { Button, Spin } from 'antd';
import { ServerIcon, UserRoundIcon, UsersRoundIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { Account } from './account.tsx';
import * as api from './api.ts';
import { Devices } from './devices.tsx';
import { Login } from './login.tsx';
import { Users } from './users.tsx';

const tabs = [
  { id: 'devices', Icon: ServerIcon, Page: Devices },
  { id: 'users', Icon: UsersRoundIcon, Page: Users },
  { id: 'account', Icon: UserRoundIcon, Page: Account }
];

export const App = () => {
  const { t } = useTranslation();
  const [session, setSession] = useState<api.Session>();
  const [error, setError] = useState('');

  useEffect(load, []);

  function load() {
    setError('');
    api.getSession().then(setSession, (error) => setError(api.errorText(error)));
  }

  if (session?.user) return <Main user={session.user} />;
  if (session) return <Login first={session.first} onLogin={load} />;
  return (
    <div className="flex h-dvh flex-col items-center justify-center space-y-5">
      {error ? (
        <>
          <span>{error}</span>
          <Button onClick={load}>{t('retry')}</Button>
        </>
      ) : (
        <Spin size="large" />
      )}
    </div>
  );
};

/** web/の設定のダイアログを、画面いっぱいに広げた形。 */
const Main = ({ user }: { user: { id: number; name: string } }) => {
  const { t } = useTranslation();
  const [hash, setHash] = useState(window.location.hash);

  useEffect(() => {
    const update = () => setHash(window.location.hash);
    window.addEventListener('hashchange', update);
    return () => window.removeEventListener('hashchange', update);
  }, []);

  const current = tabs.find((tab) => hash === `#${tab.id}`) ?? tabs[0];

  return (
    <div className="flex h-dvh">
      <nav className="flex shrink-0 flex-col space-y-0.5 bg-neutral-800 px-1 sm:w-[205px] sm:px-2">
        <div className="hidden truncate px-3 pt-10 text-xl sm:block">NanoKVM Admin</div>
        <div className="h-10 sm:h-5" />
        {tabs.map(({ id, Icon }) => (
          <a
            key={id}
            href={`#${id}`}
            aria-label={t(`${id}.title`)}
            className={`flex select-none items-center space-x-2 rounded-lg p-2 text-inherit no-underline hover:text-inherit sm:px-3 ${
              id === current.id ? 'bg-neutral-700/70' : 'hover:bg-neutral-700'
            }`}
          >
            <Icon size={16} className="shrink-0" />
            <span className="hidden truncate text-sm sm:block">{t(`${id}.title`)}</span>
          </a>
        ))}
      </nav>

      <main className="min-w-0 flex-1 overflow-y-auto bg-[#1b1b1b] px-3 pb-10 pt-14 md:px-5">
        <current.Page user={user} />
      </main>
    </div>
  );
};
