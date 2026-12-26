import { useEffect, useState, type ReactNode } from 'react';
import {
  Alert,
  Button,
  Checkbox,
  Grid,
  Input,
  Popover,
  Segmented,
  Table,
  type TableColumnType
} from 'antd';
import { RotateCwIcon, SearchIcon, Settings2Icon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { errorText } from './api.ts';
import { by, IconButton, Title } from './ui.tsx';

/** 一覧を読み、10秒ごとに読み直す。読めなければ、前の内容を残して理由を出す。 */
export function useRows<T>(get: () => Promise<T[]>, isChecking?: (row: T) => boolean) {
  const [rows, setRows] = useState<T[]>();
  const [error, setError] = useState('');

  // 確かめている途中の行があれば、結果をすぐに見せる
  const interval = isChecking && rows?.some(isChecking) ? 1000 : 10000;

  useEffect(() => {
    load();
  }, []);

  useEffect(() => {
    const timer = setInterval(load, interval);
    return () => clearInterval(timer);
  }, [interval]);

  async function load() {
    try {
      setRows(await get());
      setError('');
    } catch (error) {
      setError(errorText(error));
    }
  }

  return { rows, error, load };
}

const sizes = ['large', 'middle', 'small'] as const;

export type Column<T> = TableColumnType<T> & { key: keyof T & string; title: string };

export function List<T extends { id: number }>(props: {
  name: 'devices' | 'users';
  rows?: T[];
  error: string;
  refresh: () => Promise<void>;
  /** 検索する文字 */
  texts: (row: T) => string[];
  columns: Column<T>[];
  actions: (row: T) => ReactNode;
  /** スマホの幅のときの列 */
  narrow: TableColumnType<T>[];
  /** 1行もないときの文 */
  empty?: string;
  /** 一覧に加えるボタン */
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const isWide = Grid.useBreakpoint().md;
  const [search, setSearch] = useState('');
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [savedSize, saveSize] = useSaved(`${props.name}-size`);
  const [savedHidden, saveHidden] = useSaved(`${props.name}-hidden`);

  const size = sizes.find((size) => size === savedSize) ?? 'middle';
  const hidden = savedHidden.split(',');

  async function refresh() {
    setIsRefreshing(true);
    await props.refresh();
    setIsRefreshing(false);
  }

  const wide: TableColumnType<T>[] = props.columns
    .filter(({ key }) => !hidden.includes(key))
    .map((column) => ({ ...column, sorter: by<T>(column.key) }));
  wide.push({
    key: 'actions',
    title: t('actions'),
    fixed: 'right',
    render: (_, row) => props.actions(row)
  });

  const refreshButton = (
    <IconButton
      title={t(`${props.name}.refresh`)}
      icon={<RotateCwIcon size={16} />}
      loading={isRefreshing}
      onClick={refresh}
    />
  );

  return (
    <>
      <Title>{t(`${props.name}.title`)}</Title>

      <div className="flex flex-wrap items-center gap-2 pb-5">
        <div className="flex w-full items-center gap-2 md:w-auto md:grow">
          <Input
            allowClear
            className="flex-1 md:w-60 md:flex-none"
            prefix={<SearchIcon size={14} className="text-neutral-500" />}
            placeholder={t(`${props.name}.search`)}
            aria-label={t(`${props.name}.search`)}
            value={search}
            onChange={(event) => setSearch(event.target.value)}
          />
          {!isWide && refreshButton}
        </div>
        {props.children}
        {isWide && refreshButton}
        {isWide && (
          <Popover
            trigger="click"
            placement="bottomRight"
            content={
              <div className="flex flex-col space-y-3">
                <Segmented
                  options={sizes.map((size) => ({ value: size, label: t(`view.${size}`) }))}
                  value={size}
                  onChange={saveSize}
                />
                {props.columns.map(({ key, title }) => (
                  <Checkbox
                    key={key}
                    checked={!hidden.includes(key)}
                    onChange={({ target }) => {
                      const others = hidden.filter((name) => name !== key);
                      saveHidden((target.checked ? others : [...others, key]).join());
                    }}
                  >
                    {title}
                  </Checkbox>
                ))}
              </div>
            }
          >
            <IconButton title={t('view.title')} icon={<Settings2Icon size={16} />} />
          </Popover>
        )}
      </div>

      {props.error && (
        <Alert
          className="mb-5"
          type="error"
          showIcon
          message={props.error}
          action={<Button onClick={refresh}>{t('retry')}</Button>}
        />
      )}

      <Table<T>
        rowKey="id"
        columns={isWide ? wide : props.narrow}
        dataSource={props.rows?.filter((row) =>
          props.texts(row).some((text) => text.toLowerCase().includes(search.trim().toLowerCase()))
        )}
        loading={!props.rows}
        size={isWide ? size : 'small'}
        scroll={isWide ? { x: 'max-content' } : undefined}
        pagination={{
          showSizeChanger: true,
          showTotal: (total, [from, to]) => t('total', { from, to, total })
        }}
        locale={props.rows?.length === 0 ? { emptyText: props.empty } : undefined}
      />
    </>
  );
}

/** ブラウザーごとに覚える、表の設定。 */
function useSaved(name: string) {
  const key = `kvmadmin-${name}`;
  const [value, setValue] = useState(localStorage.getItem(key) ?? '');

  function save(value: string) {
    localStorage.setItem(key, value);
    setValue(value);
  }

  return [value, save] as const;
}
