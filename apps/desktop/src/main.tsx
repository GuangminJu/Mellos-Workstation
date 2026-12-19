import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/tokens.css';
import './styles/layout.css';
import './styles/components.css';
import { App } from './App';
import { loadLanguage } from './i18n/languageSetting';
import { setUiLanguage } from './i18n/translate';
import { parseLaunchRoute } from './rules/launchMode';

const rootElement = document.getElementById('root');
if (!rootElement) {
  throw new Error('Root mount element #root not found');
}

const route = parseLaunchRoute(window.location.search);
const root = createRoot(rootElement);

function renderApp(): void {
  if (route.isPreviewHarness) {
    void import('./preview/PreviewApp').then(({ PreviewApp }) => {
      root.render(
        <StrictMode>
          <PreviewApp route={route} />
        </StrictMode>,
      );
    });
  } else {
    root.render(
      <StrictMode>
        <App route={route} />
      </StrictMode>,
    );
  }
}

void loadLanguage().then((language) => {
  setUiLanguage(language);
  renderApp();
});
