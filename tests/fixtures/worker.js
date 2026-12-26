self.onmessage = event => {
  const parentGlobalVisible = typeof self.mainOnly !== 'undefined';
  const documentVisible = typeof self.document !== 'undefined';
  self.workerOnly = 'worker realm';
  self.postMessage({echo: event.data, parentGlobalVisible, documentVisible, workerOnly: self.workerOnly});
};
