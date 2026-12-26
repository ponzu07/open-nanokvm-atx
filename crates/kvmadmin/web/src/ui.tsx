import { forwardRef, useState, type ReactNode } from 'react';
import { LockOutlined } from '@ant-design/icons';
import {
  App,
  Button,
  Divider,
  Form,
  Grid,
  Input,
  Modal,
  Popconfirm,
  Tooltip,
  type ButtonProps
} from 'antd';
import { Trash2Icon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { errorText, Refusal } from './api.ts';

export const Title = ({ children }: { children: ReactNode }) => (
  <>
    <div className="text-base font-bold">{children}</div>
    <Divider className="opacity-50" />
  </>
);

export const IconButton = forwardRef<HTMLButtonElement, ButtonProps & { title: string }>(
  ({ title, ...props }, ref) => {
    // 指で押す画面では大きくする
    const size = Grid.useBreakpoint().md ? 'small' : 'middle';

    return (
      <Tooltip title={title} mouseEnterDelay={0.6}>
        <Button ref={ref} type="text" size={size} aria-label={title} {...props} />
      </Tooltip>
    );
  }
);

/** 押すと確かめてから消す。 */
export const DeleteButton = (props: {
  question: string;
  remove: () => Promise<void>;
  /** 消した後に一覧を読み直す */
  load: () => Promise<void>;
}) => {
  const { t } = useTranslation();
  const { message } = App.useApp();

  async function remove() {
    try {
      await props.remove();
    } catch (error) {
      message.error(errorText(error));
    }
    await props.load();
  }

  return (
    <Popconfirm
      title={<div className="max-w-[200px] [overflow-wrap:anywhere]">{props.question}</div>}
      placement="left"
      okText={t('delete')}
      okType="danger"
      onConfirm={remove}
    >
      <IconButton title={t('delete')} icon={<Trash2Icon size={16} />} danger />
    </Popconfirm>
  );
};

/** 列を並べ替える関数。数字は大きさで比べるので、IPアドレスもそのまま並ぶ。 */
export function by<T>(key: keyof T) {
  return (a: T, b: T) =>
    `${a[key] ?? ''}`.localeCompare(`${b[key] ?? ''}`, undefined, { numeric: true });
}

/** 2026-01-02 03:04:05の形にする。スウェーデンの書き方がこの形。 */
export const time = (text: string | null) => (text ? new Date(text).toLocaleString('sv') : '-');

/** サーバーが断った理由と、関係する入力欄。 */
const fields: Record<string, string> = {
  address: 'address',
  address_taken: 'address',
  name: 'name',
  mac: 'mac',
  user: 'name',
  user_taken: 'name',
  password: 'password'
};

export function FormDialog<T extends object>(props: {
  title: string;
  /** 開いたときに選ぶ入力欄 */
  focus: keyof T & string;
  initialValues?: T;
  onSubmit: (values: T) => Promise<void>;
  /** 閉じ終わった後に呼ばれる */
  onClose: () => void;
  children: ReactNode;
}) {
  const { message } = App.useApp();
  const [form] = Form.useForm();
  const [isOpen, setIsOpen] = useState(true);
  const [isLoading, setIsLoading] = useState(false);

  async function submit(values: T) {
    setIsLoading(true);
    try {
      await props.onSubmit(values);
      setIsOpen(false);
    } catch (error) {
      const name = error instanceof Refusal && fields[error.reason];
      if (name) {
        form.setFields([{ name, errors: [errorText(error)] }]);
      } else {
        message.error(errorText(error));
      }
    }
    setIsLoading(false);
  }

  return (
    <Modal
      open={isOpen}
      title={props.title}
      centered
      okButtonProps={{ htmlType: 'submit', loading: isLoading }}
      onCancel={() => setIsOpen(false)}
      afterOpenChange={(isOpen) => isOpen && form.focusField(props.focus)}
      afterClose={props.onClose}
      modalRender={(dialog) => (
        <Form
          form={form}
          layout="vertical"
          requiredMark={false}
          initialValues={props.initialValues}
          // サーバーが断った理由は、直し始めたら消す
          onValuesChange={(changed) =>
            form.setFields(Object.keys(changed).map((name) => ({ name, errors: [] })))
          }
          onFinish={submit}
        >
          {dialog}
        </Form>
      )}
    >
      <div className="pt-3">{props.children}</div>
    </Modal>
  );
}

export const NewPassword = ({
  user,
  label,
  optional
}: {
  /** パスワードを覚えるソフトに、誰のものかを伝える */
  user?: string;
  label?: string;
  optional?: boolean;
}) => {
  const { t } = useTranslation();
  const input = (placeholder: string) => (
    <Input
      prefix={<LockOutlined />}
      type="password"
      placeholder={placeholder}
      autoComplete="new-password"
    />
  );

  return (
    <>
      {user && <input hidden readOnly autoComplete="username" value={user} />}
      <Form.Item
        name="password"
        label={label}
        rules={[{ required: !optional, message: t('users.noPassword') }]}
      >
        {input(t(optional ? 'users.keepPassword' : 'users.newPassword'))}
      </Form.Item>
      <Form.Item
        name="password2"
        dependencies={['password']}
        rules={[
          ({ getFieldValue }) => ({
            validator: async (_, value = '') => {
              if (value !== (getFieldValue('password') ?? '')) {
                throw new Error(t('users.differentPassword'));
              }
            }
          })
        ]}
      >
        {input(t('users.confirmPassword'))}
      </Form.Item>
    </>
  );
};
