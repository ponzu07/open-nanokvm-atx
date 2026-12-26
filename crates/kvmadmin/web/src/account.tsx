import { useState } from 'react';
import { LogoutOutlined } from '@ant-design/icons';
import { App, Button, Divider, Popconfirm, Select } from 'antd';
import { useTranslation } from 'react-i18next';

import * as api from './api.ts';
import { languages } from './i18n.ts';
import { FormDialog, NewPassword, Title } from './ui.tsx';

export const Account = ({ user }: { user: { id: number; name: string } }) => {
  const { t, i18n } = useTranslation();
  const { message } = App.useApp();
  const [isChanging, setIsChanging] = useState(false);

  async function changePassword({ password }: { password: string }) {
    const own = (await api.getUsers()).find(({ id }) => id === user.id)!;
    await api.editUser(user.id, { ...own, password });
    message.success(t('account.changed'));
  }

  async function logout() {
    try {
      await api.logout();
      window.location.reload();
    } catch (error) {
      message.error(api.errorText(error));
    }
  }

  return (
    <div className="mx-auto max-w-[600px]">
      <Title>{t('account.title')}</Title>

      <div className="flex flex-col space-y-5">
        <div className="flex items-center justify-between">
          <span>{t('users.name')}</span>
          <Button type="text">{user.name}</Button>
        </div>

        <div className="flex items-center justify-between">
          <span>{t('users.password')}</span>
          <Button type="primary" onClick={() => setIsChanging(true)}>
            {t('account.change')}
          </Button>
        </div>
      </div>

      <Divider className="opacity-50" style={{ margin: '40px 0' }} />

      <div className="flex items-center justify-between">
        <span>{t('account.language')}</span>
        <Select
          style={{ width: 180 }}
          options={languages}
          value={i18n.language}
          onChange={(language) => {
            localStorage.setItem('language', language);
            i18n.changeLanguage(language);
          }}
        />
      </div>

      <Divider className="opacity-50" style={{ margin: '40px 0' }} />

      <div className="flex justify-center pt-3">
        <Popconfirm placement="bottom" title={t('account.confirmLogout')} onConfirm={logout}>
          <Button danger type="primary" size="large" shape="round" icon={<LogoutOutlined />}>
            {t('account.logout')}
          </Button>
        </Popconfirm>
      </div>

      {isChanging && (
        <FormDialog
          title={t('account.changePassword')}
          focus="password"
          onSubmit={changePassword}
          onClose={() => setIsChanging(false)}
        >
          <NewPassword user={user.name} />
        </FormDialog>
      )}
    </div>
  );
};
