// Same palette as the desktop (apps/desktop/src/styles.css).
import { useColorScheme } from 'react-native';

const light = {
  bg: '#f7f4ef',
  bgElev: '#fffdf9',
  bgSunken: '#efeae2',
  border: '#e2dbd0',
  text: '#1d1a16',
  textSoft: '#5d554b',
  textFaint: '#8d8477',
  accent: '#d9921f',
  accentStrong: '#b8760c',
  accentSoft: '#f6e6c8',
  accentText: '#1d1405',
  danger: '#c0392b',
  ok: '#2e7d4f',
};

const dark: typeof light = {
  bg: '#141210',
  bgElev: '#1c1916',
  bgSunken: '#100e0c',
  border: '#2c2722',
  text: '#efe9e0',
  textSoft: '#b5ab9d',
  textFaint: '#7d7468',
  accent: '#e3a23a',
  accentStrong: '#f0b85c',
  accentSoft: '#3a2c14',
  accentText: '#1d1405',
  danger: '#e0675a',
  ok: '#5fbf86',
};

export type Theme = typeof light;

export function useTheme(): Theme {
  return useColorScheme() === 'dark' ? dark : light;
}
