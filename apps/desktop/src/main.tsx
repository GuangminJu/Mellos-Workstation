import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/tokens.css';
import './styles/layout.css';
import './styles/components.css';
import { App } from './App';
import { parseLaunchRoute } from './rules/launchMode';

const rootElement = document.getElementById('root');
if (!rootElement) {
  throw new Error('Root mount element #root not found');
}

const route = parseLaunchRoute(window.location.search);
const root = createRoot(rootElement);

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
