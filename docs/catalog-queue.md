# Configure catalog templates in sequence

In the catalog, select **Add to queue** on each template you want to configure.
The queue keeps your selection order and the exact catalog pins. Use **Remove**
to drop an entry or **Clear queue** to start over. If a pin disappears from the
catalog, remove it and select a current entry.

Select **Configure next template** to open the first template's existing wizard
or the native PIM planner. Use **Return to catalog queue** to pause, or **Mark
template done and return** to remove the item. Then select **Configure next
template** when ready. The queue lives in the current app session. Each wizard
has its own choices, credentials, review, and execution controls.

For workspace discovery, enter an Azure subscription ID and select **List
workspaces**. The app queries that subscription through the signed-in Azure CLI.
Picking a result fills its Log Analytics workspace resource ID and location
together. You can enter the pair manually if discovery is unavailable. Editing
the resource ID clears the old workspace location.

A wizard uses the pair after its deployment subscription matches the workspace
subscription and both declared workspace fields are empty. Template defaults
and saved choices take precedence. Changing the wizard subscription removes
the shared values, and editing one of the shared fields clears its automatically
filled counterpart. The queue leaves the deployment region and workspace
integration mode up to each wizard.
