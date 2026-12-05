import ReactDOM from 'react-dom/client';
import { RecoveryView } from './components/manager/RecoveryView';
import { ManagerApp } from './components/manager/ManagerApp';
import { DesktopToolbar } from './components/manager/ToolsView';
import './index.css';

document.documentElement.dataset.theme = 'mono';
const mode = new URLSearchParams(window.location.search);
ReactDOM.createRoot(document.getElementById('root')!).render(
  mode.get('recovery') === '1' ? <RecoveryView /> :
    mode.get('toolbar') === '1' ? <DesktopToolbar /> : <ManagerApp />
);
