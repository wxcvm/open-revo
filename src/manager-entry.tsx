import ReactDOM from 'react-dom/client';
import { ManagerApp } from './components/manager/ManagerApp';
import { DesktopToolbar } from './components/manager/ToolsView';
import './index.css';

document.documentElement.dataset.theme = 'mono';
const toolbar = new URLSearchParams(window.location.search).get('toolbar') === '1';
ReactDOM.createRoot(document.getElementById('root')!).render(toolbar ? <DesktopToolbar /> : <ManagerApp />);
