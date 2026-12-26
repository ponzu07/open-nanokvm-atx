import { useState } from 'react';
import { Button, Form, Input, type TableColumnType } from 'antd';
import { PencilIcon, PlusIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import * as api from './api.ts';
import { List, useRows, type Column } from './list.tsx';
import { by, DeleteButton, FormDialog, IconButton, NewPassword, time } from './ui.tsx';

type User = api.User;

export const Users = () => {
  const { t } = useTranslation();
  const { rows, error, load } = useRows(api.getUsers);
  const [edited, setEdited] = useState<User | 'new'>();

  const actions = (user: User) => (
    <div className="flex space-x-1">
      <IconButton
        title={t('edit')}
        icon={<PencilIcon size={16} />}
        onClick={() => setEdited(user)}
      />
      <DeleteButton
        question={t('users.confirmDelete', { name: user.name })}
        remove={() => api.deleteUser(user.id)}
        load={load}
      />
    </div>
  );

  const columns: Column<User>[] = [
    { key: 'id', title: 'ID', dataIndex: 'id' },
    { key: 'name', title: t('users.name'), dataIndex: 'name' },
    { key: 'phone', title: t('users.phone'), render: (_, user) => user.phone || '-' },
    { key: 'email', title: t('users.email'), render: (_, user) => user.email || '-' },
    { key: 'created', title: t('users.created'), render: (_, user) => time(user.created) }
  ];

  const narrow: TableColumnType<User>[] = [
    {
      key: 'name',
      title: t('users.name'),
      sorter: by<User>('name'),
      render: (_, user) => (
        <div className="flex flex-col [overflow-wrap:anywhere]">
          <span>{user.name}</span>
          <span className="text-xs text-neutral-500">{user.phone}</span>
          <span className="text-xs text-neutral-500">{user.email}</span>
        </div>
      )
    },
    { key: 'actions', title: t('actions'), render: (_, user) => actions(user) }
  ];

  return (
    <>
      <List
        name="users"
        rows={rows}
        error={error}
        refresh={load}
        texts={({ name }) => [name]}
        columns={columns}
        actions={actions}
        narrow={narrow}
      >
        <Button
          type="primary"
          className="grow md:grow-0"
          icon={<PlusIcon size={16} />}
          onClick={() => setEdited('new')}
        >
          {t('users.add')}
        </Button>
      </List>

      {edited && (
        <UserDialog
          user={edited === 'new' ? undefined : edited}
          onSaved={load}
          onClose={() => setEdited(undefined)}
        />
      )}
    </>
  );
};

const UserDialog = ({
  user,
  onSaved,
  onClose
}: {
  user?: User;
  onSaved: () => Promise<void>;
  onClose: () => void;
}) => {
  const { t } = useTranslation();

  async function save(form: api.UserForm) {
    await (user ? api.editUser(user.id, form) : api.addUser(form));
    await onSaved();
  }

  return (
    <FormDialog
      title={t(user ? 'users.edit' : 'users.add')}
      focus="name"
      initialValues={{ name: '', phone: '', email: '', ...user, password: '' }}
      onSubmit={save}
      onClose={onClose}
    >
      <Form.Item
        name="name"
        label={t('users.name')}
        rules={[{ required: true, message: t('users.noName') }]}
      >
        <Input maxLength={64} autoComplete="off" />
      </Form.Item>
      <Form.Item name="phone" label={t('users.phone')}>
        <Input type="tel" maxLength={100} autoComplete="off" />
      </Form.Item>
      <Form.Item name="email" label={t('users.email')}>
        <Input maxLength={100} autoComplete="off" />
      </Form.Item>
      <NewPassword label={t('users.password')} optional={!!user} />
    </FormDialog>
  );
};
