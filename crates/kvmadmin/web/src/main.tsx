import { StrictMode } from 'react';
import { App as Antd, ConfigProvider, theme } from 'antd';
import en from 'antd/es/locale/en_US';
import ja from 'antd/es/locale/ja_JP';
import zh from 'antd/es/locale/zh_CN';
import { createRoot } from 'react-dom/client';
import { useTranslation } from 'react-i18next';

import { App } from './app.tsx';

import './index.css';

const locales = { en, ja, zh };

const Root = () => {
  const { i18n } = useTranslation();

  return (
    <ConfigProvider
      theme={{ algorithm: theme.darkAlgorithm }}
      locale={locales[i18n.language as keyof typeof locales]}
      // 「変更」のような2文字のボタンに、中国語向けの空白を入れさせない
      button={{ autoInsertSpace: false }}
    >
      <Antd>
        <App />
      </Antd>
    </ConfigProvider>
  );
};

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <Root />
  </StrictMode>
);
