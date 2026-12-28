(function () {
  var button = document.getElementById("copy-prompt");
  var text = document.getElementById("prompt");
  if (!button || !text) return;
  button.hidden = false;
  function done() {
    button.textContent = "Copied";
    setTimeout(function () { button.textContent = "Copy prompt"; }, 2000);
  }
  function select() {
    text.closest("details").open = true;
    getSelection().selectAllChildren(text);
    if (document.execCommand("copy")) done();
  }
  button.addEventListener("click", function () {
    if (!navigator.clipboard) return select();
    navigator.clipboard.writeText(text.textContent).then(done, select);
  });
})();
