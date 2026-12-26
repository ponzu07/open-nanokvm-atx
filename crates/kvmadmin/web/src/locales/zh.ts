const zh = {
  translation: {
    ok: '确定',
    edit: '编辑',
    delete: '删除',
    actions: '操作',
    retry: '重试',
    total: '第 {{from}}-{{to}} 条,共 {{total}} 条',
    login: {
      button: '登录',
      first: '首次登录请使用',
      new: '请设置您自己的密码。初始密码将不再有效。',
      forgot: '忘记密码',
      reset1: '其他用户可以在用户列表中为您设置新密码。',
      reset2:
        '如果所有人都无法登录,请通过 SSH 连接 NanoKVM,将文件中 "users" 的内容改为 {}。之后首次登录恢复为 admin / admin。设备列表会保留。'
    },
    devices: {
      title: '设备列表',
      device: '设备',
      address: 'IP 地址',
      remark: '备注',
      status: '状态',
      source: '来源',
      lastSeen: '最后在线',
      online: '在线',
      offline: '离线',
      checking: '检测中',
      taken: '其他设备响应',
      takenHint: '此 IP 地址现在属于其他设备。请重新发现设备,或修改地址。',
      manual: '手动添加',
      discovered: '自动发现',
      search: 'IP、mDNS、MAC 或备注',
      discover: '发现设备',
      add: '添加设备',
      edit: '编辑设备',
      refresh: '立即检测',
      visit: '访问',
      confirmDelete: '从列表中删除 {{name}}?',
      noAddress: '请输入 IP 地址',
      empty: '还没有设备。请自动发现,或通过 IP 地址添加。',
      found: '发现 {{found}} 台设备,新增 {{added}} 台',
      notFound: '没有 NanoKVM 响应',
      notFoundHint: '请在每台 NanoKVM 的设备设置中启用 mDNS。其他网络中的设备需要手动添加。'
    },
    users: {
      title: '用户列表',
      name: '用户名',
      password: '密码',
      phone: '电话',
      email: '邮箱',
      created: '创建时间',
      search: '用户名',
      add: '添加用户',
      edit: '编辑用户',
      refresh: '刷新',
      confirmDelete: '删除用户 {{name}}?',
      newPassword: '新密码',
      keepPassword: '留空则不修改密码',
      confirmPassword: '再次输入新密码',
      noName: '请输入用户名',
      noPassword: '请输入密码',
      differentPassword: '两次输入的密码不一致'
    },
    account: {
      title: '账号',
      change: '修改',
      changePassword: '修改密码',
      changed: '密码已修改',
      language: '语言',
      logout: '退出登录',
      confirmLogout: '确定要退出登录吗?'
    },
    view: {
      title: '表格设置',
      large: '宽松',
      middle: '标准',
      small: '紧凑'
    },
    errors: {
      login: '用户名或密码错误',
      wait: '登录失败次数过多,请在 {{minutes}} 分钟后重试。',
      password: '密码至少需要 8 个字符',
      user: '此用户名不可用',
      user_taken: '此用户名已被使用',
      last_user: '不能删除最后一个用户',
      address: '这不是设备的 IP 地址',
      address_taken: '此 IP 地址已在列表中',
      name: '这不是主机名',
      mac: '这不是 MAC 地址',
      text: '文字过长或包含不可用的字符',
      gone: '其他用户已将其删除',
      storage: '无法保存。请检查 NanoKVM 的剩余空间。',
      internal: 'NanoKVM 发生错误。原因请查看 kvmadmin.service 的日志。',
      origin: '服务器不认可此页面。反向代理必须原样传递 Host 请求头。',
      unexpected: '服务器返回了意外的响应(HTTP {{status}})',
      network: 'NanoKVM Admin 没有响应'
    }
  }
};

export default zh;
