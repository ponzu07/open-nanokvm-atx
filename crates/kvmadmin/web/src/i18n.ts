import i18n from 'i18next';
import { initReactI18next } from 'react-i18next';

import en from './locales/en.ts';
import ja from './locales/ja.ts';
import zh from './locales/zh.ts';

const resources = { en, ja, zh };

export const languages = [
  { value: 'en', label: 'English' },
  { value: 'zh', label: '简体中文' },
  { value: 'ja', label: '日本語' }
];

const wanted = [localStorage.getItem('language'), ...navigator.languages];
const lng = wanted.map((name) => name?.split('-')[0]).find((name) => name && name in resources);

i18n.on('languageChanged', (language) => {
  document.documentElement.lang = language;
});
i18n.use(initReactI18next).init({
  resources,
  lng: lng ?? 'en',
  fallbackLng: 'en',
  interpolation: { escapeValue: false }
});

export default i18n;
