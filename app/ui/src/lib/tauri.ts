import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Api } from './api';

const image = async (type: string, command: string, args: Record<string, unknown>) =>
  new Blob([await invoke<ArrayBuffer>(command, args)], { type });

export function create(): Api {
  const listening: Promise<unknown>[] = [];
  return {
    on: (name, handler) => void listening.push(listen(name, (e) => handler(e.payload as never))),
    appInfo: () => invoke('app_info'),
    getSettings: () => invoke('get_settings'),
    saveSettings: (settings) => invoke('save_settings', { settings }),
    startDiscovery: () => invoke('start_discovery'),
    stopDiscovery: () => invoke('stop_discovery'),
    probePrinter: (ip) => invoke('probe_printer', { ip }),
    selectPrinter: (printer) => invoke('select_printer', { printer }),
    refreshStatus: () => invoke('refresh_status'),
    getNetworkInfo: () => invoke('get_network_info'),
    requestWifiName: () => invoke('request_wifi_name'),
    pickFiles: () => invoke('pick_files'),
    documentInfo: (path, password) => invoke('document_info', { path, password }),
    cancelDocument: () => invoke('cancel_document'),
    exportDocument: (path, pages, name) => invoke('export_document', { path, pages, name }),
    closeDocuments: (paths) => invoke('close_documents', { paths }),
    documentPreview: (path, page, maxPx) => image('image/png', 'document_preview', { path, page, maxPx }),
    startPrint: (request) => invoke('start_print', { request }),
    startScan: (request) => invoke('start_scan', { request }),
    startCopy: (request) => invoke('start_copy', { request }),
    printScanned: (pageIds, options) => invoke('print_scanned', { pageIds, options }),
    runningJobs: () => invoke('running_jobs'),
    cancelJob: (id) => invoke('cancel_job', { id }),
    pageImage: (pageId, maxPx) => image('image/jpeg', 'page_image', { pageId, maxPx }),
    cardPreview: (side) => image('image/jpeg', 'card_preview', { side }),
    rotatePage: (pageId) => invoke('rotate_page', { pageId }),
    deletePage: (pageId) => invoke('delete_page', { pageId }),
    saveScan: (pageIds, format, name) => invoke('save_scan', { pageIds, format, name }),
    shareScan: (pageIds, format, name) => invoke('share_scan', { pageIds, format, name }),
    startDiagnostics: () => invoke('start_diagnostics'),
    applyFix: (fix) => invoke('apply_fix', { fix }),
    startSetup: (request) => invoke('start_setup', { request }),
    pickDriver: () => invoke('pick_driver'),
    openDriverPage: () => invoke('open_driver_page'),
    exportReport: () => invoke('export_report'),
    openSaved: () => invoke('open_saved'),
    printServiceEnabled: () => invoke('print_service_enabled'),
    openPrintServiceSettings: () => invoke('open_print_service_settings'),
    // What came before anybody listened is told again now, so everybody has to.
    ready: () => Promise.all(listening).then(() => invoke('ui_ready')),
  };
}
