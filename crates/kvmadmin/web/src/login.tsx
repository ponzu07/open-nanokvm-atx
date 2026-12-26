import { useState } from 'react';
import { LockOutlined, UserOutlined } from '@ant-design/icons';
import { Button, Card, Form, Input, Modal, Typography } from 'antd';
import { useTranslation } from 'react-i18next';

import * as api from './api.ts';
import icon from './icon.svg';
import { NewPassword } from './ui.tsx';

type Props = { first: boolean; onLogin: () => void };
type Account = { name: string; password: string };

export const Login = ({ first, onLogin }: Props) => {
  const { t } = useTranslation();
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState('');
  /** 最初のログインで、新しいパスワードを決めている人 */
  const [account, setAccount] = useState<Account>();

  async function login({ name, password }: Account, newPassword?: string) {
    setIsLoading(true);
    setError('');
    try {
      await api.login(name, password, newPassword);
      onLogin();
    } catch (error) {
      if (error instanceof api.Refusal && error.reason === 'new_password') {
        setAccount({ name, password });
      } else {
        setError(api.errorText(error));
      }
      setIsLoading(false);
    }
  }

  const button = (
    <>
      {error && <div className="pb-2 text-red-500">{error}</div>}
      <Button type="primary" htmlType="submit" className="w-full" loading={isLoading}>
        {t('login.button')}
      </Button>
    </>
  );

  return (
    <div className="flex h-dvh flex-col items-center justify-center">
      <img src={icon} alt="" className="pb-4" />
      {account ? (
        <Form
          key="new"
          style={{ width: 300 }}
          onFinish={({ password }: Account) => login(account, password)}
        >
          <div className="pb-4 text-center">{t('login.new')}</div>
          <NewPassword user={account.name} />
          {button}
        </Form>
      ) : (
        <Form key="login" style={{ width: 300 }} onFinish={login}>
          {first && (
            <div className="pb-4 text-center">
              {t('login.first')}
              <br />
              <Typography.Text code>admin</Typography.Text>/
              <Typography.Text code>admin</Typography.Text>
            </div>
          )}
          <Form.Item name="name" rules={[{ required: true, message: t('users.noName') }]}>
            <Input
              prefix={<UserOutlined />}
              placeholder={t('users.name')}
              autoComplete="username"
              autoCapitalize="none"
            />
          </Form.Item>
          <Form.Item name="password" rules={[{ required: true, message: t('users.noPassword') }]}>
            <Input
              prefix={<LockOutlined />}
              type="password"
              placeholder={t('users.password')}
              autoComplete="current-password"
            />
          </Form.Item>
          {button}
          {!first && <ForgotPassword />}
        </Form>
      )}
    </div>
  );
};

const ForgotPassword = () => {
  const { t } = useTranslation();
  const [isOpen, setIsOpen] = useState(false);

  return (
    <div className="flex justify-end pt-6 text-sm">
      <span
        className="cursor-pointer text-neutral-300 underline underline-offset-4"
        onClick={() => setIsOpen(true)}
      >
        {t('login.forgot')}
      </span>

      <Modal
        title={t('login.forgot')}
        open={isOpen}
        onCancel={() => setIsOpen(false)}
        closeIcon={null}
        footer={null}
        centered
      >
        <Card style={{ marginTop: 20 }}>
          <ul className="m-0 flex flex-col space-y-3 ps-4">
            <li>{t('login.reset1')}</li>
            <li>
              {t('login.reset2')}
              <pre className="mb-0 whitespace-pre-wrap text-xs">
                {
                  'systemctl stop kvmadmin\nnano /etc/kvmadmin/kvmadmin.json\nsystemctl start kvmadmin'
                }
              </pre>
            </li>
          </ul>
        </Card>
        <div className="flex justify-center pb-3 pt-10">
          <Button type="primary" className="w-24" onClick={() => setIsOpen(false)}>
            {t('ok')}
          </Button>
        </div>
      </Modal>
    </div>
  );
};
