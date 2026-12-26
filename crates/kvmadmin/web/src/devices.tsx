import { useState } from 'react';
import { App, Badge, Button, Form, Input, Tooltip, Typography, type TableColumnType } from 'antd';
import { ExternalLinkIcon, PencilIcon, PlusIcon, RadarIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import * as api from './api.ts';
import { List, useRows, type Column } from './list.tsx';
import { by, DeleteButton, FormDialog, IconButton, time } from './ui.tsx';

type Device = api.Device;

const badges = {
  checking: 'processing',
  online: 'success',
  offline: 'error',
  taken: 'warning'
} as const;

export const Devices = () => {
  const { t } = useTranslation();
  const { message, modal } = App.useApp();
  const { rows, error, load } = useRows(api.getDevices, ({ status }) => status === 'checking');
  const [isDiscovering, setIsDiscovering] = useState(false);
  const [edited, setEdited] = useState<Device | 'new'>();

  async function check() {
    try {
      await api.checkDevices();
    } catch (error) {
      message.error(api.errorText(error));
    }
    await load();
  }

  async function discover() {
    setIsDiscovering(true);
    try {
      const { found, added } = await api.discoverDevices();
      if (found) {
        message.success(t('devices.found', { found, added }));
      } else {
        modal.info({
          title: t('devices.notFound'),
          content: t('devices.notFoundHint'),
          centered: true
        });
      }
    } catch (error) {
      message.error(api.errorText(error));
    }
    await load();
    setIsDiscovering(false);
  }

  // アドレスを別の機器に取られた行から、その機器を開かせない
  const canOpen = (device: Device, host: string) =>
    host !== device.address || device.status !== 'taken';

  const link = (device: Device, host: string) =>
    canOpen(device, host) ? (
      <Typography.Link href={url(device, host)} target="_blank">
        {host}
      </Typography.Link>
    ) : (
      <span>{host}</span>
    );

  const status = ({ status }: Device) => (
    <Tooltip title={status === 'taken' && t('devices.takenHint')} trigger={['hover', 'click']}>
      <Badge status={badges[status]} text={t(`devices.${status}`)} />
    </Tooltip>
  );

  const actions = (device: Device) => (
    <div className="flex space-x-1">
      <IconButton
        title={t('devices.visit')}
        icon={<ExternalLinkIcon size={16} />}
        href={url(device, device.address)}
        target="_blank"
        disabled={!canOpen(device, device.address)}
      />
      <IconButton
        title={t('edit')}
        icon={<PencilIcon size={16} />}
        onClick={() => setEdited(device)}
      />
      <DeleteButton
        question={t('devices.confirmDelete', { name: device.remark || device.address })}
        remove={() => api.deleteDevice(device.id)}
        load={load}
      />
    </div>
  );

  const columns: Column<Device>[] = [
    { key: 'id', title: 'ID', dataIndex: 'id' },
    { key: 'address', title: t('devices.address'), render: (_, row) => link(row, row.address) },
    { key: 'name', title: 'mDNS', render: (_, row) => (row.name ? link(row, row.name) : '-') },
    { key: 'mac', title: 'MAC', render: (_, row) => row.mac || '-' },
    {
      key: 'remark',
      title: t('devices.remark'),
      render: (_, row) => <div className="max-w-xs">{row.remark || '-'}</div>
    },
    { key: 'status', title: t('devices.status'), render: (_, row) => status(row) },
    { key: 'source', title: t('devices.source'), render: (_, row) => t(`devices.${row.source}`) },
    { key: 'last_seen', title: t('devices.lastSeen'), render: (_, row) => time(row.last_seen) }
  ];

  const narrow: TableColumnType<Device>[] = [
    {
      key: 'address',
      title: t('devices.device'),
      sorter: by<Device>('address'),
      render: (_, row) => (
        <div className="flex flex-col [overflow-wrap:anywhere]">
          {row.remark && <span>{row.remark}</span>}
          {link(row, row.address)}
          {row.name && link(row, row.name)}
          <span className="text-xs text-neutral-500">{row.mac}</span>
          <span className="text-xs text-neutral-500">{time(row.last_seen)}</span>
        </div>
      )
    },
    {
      key: 'status',
      title: t('devices.status'),
      sorter: by<Device>('status'),
      render: (_, row) => (
        <div className="flex flex-col space-y-2">
          {status(row)}
          {actions(row)}
        </div>
      )
    }
  ];

  return (
    <>
      <List
        name="devices"
        rows={rows}
        error={error}
        refresh={check}
        texts={({ address, name, mac, remark }) => [address, name, mac, remark]}
        columns={columns}
        actions={actions}
        narrow={narrow}
        empty={t('devices.empty')}
      >
        <Button
          type="primary"
          className="grow md:grow-0"
          icon={<RadarIcon size={16} />}
          loading={isDiscovering}
          onClick={discover}
        >
          {t('devices.discover')}
        </Button>
        <Button
          className="grow md:grow-0"
          icon={<PlusIcon size={16} />}
          onClick={() => setEdited('new')}
        >
          {t('devices.add')}
        </Button>
      </List>

      {edited && (
        <DeviceDialog
          device={edited === 'new' ? undefined : edited}
          onSaved={load}
          onClose={() => setEdited(undefined)}
        />
      )}
    </>
  );
};

const DeviceDialog = ({
  device,
  onSaved,
  onClose
}: {
  device?: Device;
  onSaved: () => Promise<void>;
  onClose: () => void;
}) => {
  const { t } = useTranslation();

  async function save(form: api.DeviceForm) {
    await (device ? api.editDevice(device.id, form) : api.addDevice(form));
    await onSaved();
  }

  return (
    <FormDialog
      title={t(device ? 'devices.edit' : 'devices.add')}
      focus="address"
      initialValues={device ?? { address: '', name: '', mac: '', remark: '' }}
      onSubmit={save}
      onClose={onClose}
    >
      <Form.Item
        name="address"
        label={t('devices.address')}
        rules={[{ required: true, message: t('devices.noAddress') }]}
      >
        <Input placeholder="192.168.1.10" />
      </Form.Item>
      <Form.Item name="name" label="mDNS">
        <Input placeholder="kvm-1a2b.local" />
      </Form.Item>
      <Form.Item name="mac" label="MAC">
        <Input placeholder="48:da:35:00:00:00" />
      </Form.Item>
      <Form.Item name="remark" label={t('devices.remark')}>
        <Input maxLength={200} />
      </Form.Item>
    </FormDialog>
  );
};

function url(device: Device, host: string) {
  return `${device.scheme}://${host.includes(':') ? `[${host}]` : host}/`;
}
