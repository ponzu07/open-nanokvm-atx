const en = {
  translation: {
    ok: 'OK',
    edit: 'Edit',
    delete: 'Delete',
    actions: 'Actions',
    retry: 'Try again',
    total: '{{from}}-{{to}} of {{total}}',
    login: {
      button: 'Login',
      first: 'The first login is',
      new: 'Choose your own password. The first one will no longer work.',
      forgot: 'Forgot password?',
      reset1: 'Any other user can set a new password for you in the user list.',
      reset2:
        'If nobody can log in, connect to the NanoKVM by SSH and change the "users" part of the file to {}. The first login is then admin / admin again. The devices stay.'
    },
    devices: {
      title: 'Device List',
      device: 'Device',
      address: 'IP address',
      remark: 'Remark',
      status: 'Status',
      source: 'Source',
      lastSeen: 'Last seen',
      online: 'Online',
      offline: 'Offline',
      checking: 'Checking',
      taken: 'Another device answers',
      takenHint:
        'This IP address now belongs to another device. Discover the devices again, or correct the address.',
      manual: 'Manual',
      discovered: 'Discovered',
      search: 'IP, mDNS, MAC or remark',
      discover: 'Discover Devices',
      add: 'Add Device',
      edit: 'Edit Device',
      refresh: 'Check now',
      visit: 'Visit',
      confirmDelete: 'Remove {{name}} from the list?',
      noAddress: 'Please enter an IP address',
      empty: 'No devices yet. Discover them, or add them by IP address.',
      found: '{{found}} found, {{added}} new',
      notFound: 'No NanoKVM answered',
      notFoundHint:
        'Turn on mDNS in the device settings of each NanoKVM. Devices in other networks have to be added by hand.'
    },
    users: {
      title: 'User List',
      name: 'Username',
      password: 'Password',
      phone: 'Phone',
      email: 'Email',
      created: 'Created',
      search: 'Username',
      add: 'Add User',
      edit: 'Edit User',
      refresh: 'Refresh',
      confirmDelete: 'Delete the user {{name}}?',
      newPassword: 'New password',
      keepPassword: 'Leave empty to keep the password',
      confirmPassword: 'New password again',
      noName: 'Please enter a username',
      noPassword: 'Please enter a password',
      differentPassword: 'The passwords do not match'
    },
    account: {
      title: 'Account',
      change: 'Update',
      changePassword: 'Change Password',
      changed: 'The password was changed',
      language: 'Language',
      logout: 'Logout',
      confirmLogout: 'Are you sure you want to logout?'
    },
    view: {
      title: 'Table settings',
      large: 'Large',
      middle: 'Medium',
      small: 'Compact'
    },
    errors: {
      login: 'Wrong username or password',
      wait: 'Too many failed logins. Try again in {{minutes}} min.',
      password: 'The password needs at least 8 characters',
      user: 'This username cannot be used',
      user_taken: 'This username is already in use',
      last_user: 'The last user cannot be deleted',
      address: 'This is not the IP address of a device',
      address_taken: 'This IP address is already in the list',
      name: 'This is not a host name',
      mac: 'This is not a MAC address',
      text: 'The text is too long or has characters that cannot be used',
      gone: 'Somebody else has already deleted it',
      storage: 'Could not save. Check the free space of the NanoKVM.',
      internal:
        'Something went wrong on the NanoKVM. The reason is in the log of kvmadmin.service.',
      origin:
        'The server does not recognize this page as its own. A reverse proxy has to pass on the Host header unchanged.',
      unexpected: 'Unexpected answer from the server (HTTP {{status}})',
      network: 'NanoKVM Admin does not answer'
    }
  }
};

export default en;
